//! Putting a copy back.
//!
//! The copy is put together beside whatever is there, in schemas of its own,
//! and takes their place in one step at the end. Until that step nothing has
//! been touched: a copy that turns out cut short, or a machine switched off
//! halfway, leaves the installation as it was.
//!
//! Each schema is first brought to the version the copy was taken at, the rows
//! go in, and only then come the migrations written since. So an old copy
//! arrives in a new austeris by the same road the installation it was taken
//! from would have.

use std::time::Duration;

use anyhow::{Context, Result, bail};
use austeris_common::{Config, db, migrate};
use sqlx::{AssertSqlSafe, Connection, PgConnection, PgPool};

use super::catalogue::{self, Table, quoted};
use super::file::{Counts, Header, Reader};
use crate::service::Service;

/// Rows written in one statement, and how much text at most.
const ROWS: usize = 500;
const BYTES: usize = 4 * 1024 * 1024;

/// Where a schema is put together before it takes its place.
fn incoming(schema: &str) -> String {
    format!("{schema}_incoming")
}

/// Whether this austeris can put a copy back.
///
/// # Errors
///
/// When the copy was taken at a schema this version does not have.
pub fn can_read(header: &Header) -> Result<()> {
    for (schema, version) in &header.schemas {
        let known = Service::ALL
            .iter()
            .find(|service| service.schema() == Some(schema))
            .and_then(|service| service.migrator())
            .is_some_and(|migrator| migrator.version_exists(*version));
        if !known {
            bail!(
                "this copy was taken by austeris {}, whose {schema} schema is at {version}; this one ({}) has no such version - restore it with that austeris or a newer one",
                header.austeris,
                env!("CARGO_PKG_VERSION")
            );
        }
    }
    Ok(())
}

/// Refuses while austeris serves this database: what it recorded meanwhile
/// would be gone, and it would go on with what it remembers of the old books.
///
/// # Errors
///
/// When it does, or the database cannot say.
pub async fn nobody_else_is_here(connection: &mut PgConnection) -> Result<()> {
    // A connection just closed - by a container stopped a moment ago, or by
    // this very command - is listed for a moment longer.
    for _ in 0..20 {
        let serving: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_stat_activity
              WHERE datname = current_database() AND application_name = $1 AND pid <> pg_backend_pid()",
        )
        .bind(db::APPLICATION_NAME)
        .fetch_one(&mut *connection)
        .await
        .context("asking who else is connected")?;
        if serving == 0 {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    bail!("austeris is running on this database; stop it first - `docker compose stop austeris` - and start it again afterwards")
}

/// Puts the copy together and has it take the place of what is there.
///
/// # Errors
///
/// When the copy is not whole or not one of this austeris's, or the database
/// refuses it. Whatever was there is there still.
pub async fn read(config: &Config, mut copy: Reader) -> Result<(Header, Counts)> {
    can_read(copy.header())?;
    let mut connection = db::connection(config, "austeris-restore").await?;
    nobody_else_is_here(&mut connection).await?;
    // Left by a restore that never got to its last step.
    clear_away(&mut connection).await?;

    let put_together = put_together(config, &mut connection, &mut copy).await;
    let put_in_place = match put_together {
        Ok(rows) => take_their_place(&mut connection, copy.header()).await.map(|()| rows),
        Err(error) => Err(error),
    };
    match put_in_place {
        Ok(rows) => Ok((copy.header().clone(), rows)),
        Err(error) => {
            if let Err(left) = clear_away(&mut connection).await {
                tracing::warn!(error = format!("{left:#}"), "the unfinished schemas stay; the next restore clears them away");
            }
            Err(error)
        }
    }
}

/// The copy, in schemas beside the real ones, at this austeris's version.
async fn put_together(config: &Config, connection: &mut PgConnection, copy: &mut Reader) -> Result<Counts> {
    let mut pools: Vec<(Service, PgPool)> = Vec::new();
    for &service in Service::ALL {
        let (Some(schema), Some(migrator)) = (service.schema(), service.migrator()) else {
            continue;
        };
        let Some(version) = copy.header().schemas.get(schema) else {
            // Taken before there was such a service: it makes its schema when
            // it first starts, as it would have there.
            continue;
        };
        let pool = db::connect(config, &incoming(schema)).await?;
        migrate::run_to(&pool, migrator, *version)
            .await
            .with_context(|| format!("making the {schema} schema as it was at {version}"))?;
        pools.push((service, pool));
    }

    let rows = fill(connection, copy).await?;

    for (service, pool) in &pools {
        if *service == Service::Ledger {
            // The rules the database holds a write to were out of the way
            // while the rows went in, so the one that makes it a ledger is
            // asked for in so many words.
            let unbalanced = austeris_ledger::repository::unbalanced(pool).await?;
            if let Some(entry) = unbalanced.first() {
                bail!("the copy does not add up: {entry}");
            }
        }
        if let Some(migrator) = service.migrator() {
            migrate::run(pool, migrator)
                .await
                .with_context(|| format!("bringing the {service} schema up to this version"))?;
        }
    }
    for (_, pool) in pools {
        pool.close().await;
    }
    Ok(rows)
}

/// Writes every row of the copy into the schemas made for it.
async fn fill(connection: &mut PgConnection, copy: &mut Reader) -> Result<Counts> {
    let mut transaction = connection.begin().await.context("starting to write the copy")?;
    let mut tables: Vec<(String, String, Table)> = Vec::new();
    for schema in copy.header().schemas.keys() {
        let place = incoming(schema);
        for table in catalogue::tables(&mut transaction, &place, schema).await? {
            tables.push((format!("{schema}.{}", table.name), place.clone(), table));
        }
    }

    // What the triggers do on a write was done when the rows were first
    // written, and is in the copy: the history, the order of the accounts,
    // the aliases. Done again, every entry would have been created today, by
    // nobody. The references between the tables are not triggers of ours, and
    // stay on guard.
    for (name, place, table) in &tables {
        let at = format!("{}.{}", quoted(place), quoted(&table.name));
        sqlx::query(AssertSqlSafe(format!("ALTER TABLE {at} DISABLE TRIGGER USER")))
            .execute(&mut *transaction)
            .await
            .with_context(|| format!("preparing {name}"))?;
    }
    // A migration may have put rows of its own in; the copy has its own.
    let every: Vec<String> = tables
        .iter()
        .map(|(_, place, table)| format!("{}.{}", quoted(place), quoted(&table.name)))
        .collect();
    if !every.is_empty() {
        sqlx::query(AssertSqlSafe(format!("TRUNCATE {} CASCADE", every.join(", "))))
            .execute(&mut *transaction)
            .await
            .context("emptying the new schemas")?;
    }

    let mut batch = Batch::default();
    let rows = loop {
        let Some((name, row)) = copy.next_row()? else {
            batch.write(&mut transaction, &tables).await?;
            break copy.counts().clone();
        };
        if batch.table.as_deref() != Some(name.as_str()) {
            batch.write(&mut transaction, &tables).await?;
            let Some((_, _, table)) = tables.iter().find(|(known, _, _)| *known == name) else {
                bail!("the copy has rows of `{name}`, and austeris had no such table at that version");
            };
            same_columns(table, &name, row.get())?;
            batch.whole = table.refers_to_itself;
            batch.table = Some(name);
        }
        batch.rows.push(row.get().to_owned());
        batch.bytes += row.get().len();
        // A table whose rows point at one another goes in at once: the
        // database checks a reference as a statement ends, and a category may
        // be written before its parent.
        if !batch.whole && (batch.rows.len() >= ROWS || batch.bytes >= BYTES) {
            batch.write(&mut transaction, &tables).await?;
        }
    };

    for (name, place, table) in &tables {
        carry_on_counting(&mut transaction, place, table)
            .await
            .with_context(|| format!("finishing {name}"))?;
        let at = format!("{}.{}", quoted(place), quoted(&table.name));
        sqlx::query(AssertSqlSafe(format!("ALTER TABLE {at} ENABLE TRIGGER USER")))
            .execute(&mut *transaction)
            .await
            .with_context(|| format!("finishing {name}"))?;
    }
    transaction.commit().await.context("writing the copy")?;
    Ok(rows)
}

/// Rows of one table on their way in.
#[derive(Default)]
struct Batch {
    table: Option<String>,
    rows: Vec<String>,
    bytes: usize,
    whole: bool,
}

impl Batch {
    async fn write(&mut self, connection: &mut PgConnection, tables: &[(String, String, Table)]) -> Result<()> {
        let rows = std::mem::take(&mut self.rows);
        self.bytes = 0;
        let Some((name, place, table)) = tables.iter().find(|(name, _, _)| Some(name) == self.table.as_ref()) else {
            return Ok(());
        };
        if rows.is_empty() {
            return Ok(());
        }
        sqlx::query(AssertSqlSafe(table.writing(place)))
            .bind(format!("[{}]", rows.join(",")))
            .execute(connection)
            .await
            .with_context(|| format!("writing {name}"))?;
        Ok(())
    }
}

/// Refuses a row whose columns are not the table's: PostgreSQL would leave out
/// what it does not know without a word.
fn same_columns(table: &Table, name: &str, row: &str) -> Result<()> {
    let row: std::collections::BTreeMap<String, &serde_json::value::RawValue> =
        serde_json::from_str(row).with_context(|| format!("reading a row of {name}"))?;
    let written: Vec<&str> = row.keys().map(String::as_str).collect();
    let mut expected: Vec<&str> = table.columns.iter().map(|column| column.name.as_str()).collect();
    expected.sort_unstable();
    if written != expected {
        bail!("the rows of `{name}` in the copy have the columns {written:?}, and the table had {expected:?} at that version");
    }
    Ok(())
}

/// Moves what hands out a table's ids past the ones the copy brought: a row
/// written with its id does not move it, and the next one would be a second
/// row of the first id.
async fn carry_on_counting(connection: &mut PgConnection, place: &str, table: &Table) -> Result<()> {
    let at = format!("{}.{}", quoted(place), quoted(&table.name));
    for column in &table.columns {
        let sequence: Option<String> = sqlx::query_scalar("SELECT pg_get_serial_sequence($1, $2)")
            .bind(&at)
            .bind(&column.name)
            .fetch_one(&mut *connection)
            .await
            .context("looking for the ids it hands out")?;
        let Some(sequence) = sequence else { continue };
        sqlx::query(AssertSqlSafe(format!(
            "SELECT setval($1::text::regclass, coalesce((SELECT max({}) FROM {at}), 0) + 1, false)",
            quoted(&column.name)
        )))
        .bind(sequence)
        .execute(&mut *connection)
        .await
        .context("moving past the ids the copy brought")?;
    }
    Ok(())
}

/// The one step: what was there goes, and the copy is there.
async fn take_their_place(connection: &mut PgConnection, header: &Header) -> Result<()> {
    // Started since the copy began going in.
    nobody_else_is_here(connection).await?;
    let mut transaction = connection.begin().await.context("putting the copy in its place")?;
    for schema in Service::ALL.iter().filter_map(|service| service.schema()) {
        sqlx::query(AssertSqlSafe(format!("DROP SCHEMA IF EXISTS {} CASCADE", quoted(schema))))
            .execute(&mut *transaction)
            .await
            .with_context(|| format!("clearing the {schema} schema"))?;
        if header.schemas.contains_key(schema) {
            sqlx::query(AssertSqlSafe(format!(
                "ALTER SCHEMA {} RENAME TO {}",
                quoted(&incoming(schema)),
                quoted(schema)
            )))
            .execute(&mut *transaction)
            .await
            .with_context(|| format!("putting the {schema} schema in its place"))?;
        }
    }
    transaction.commit().await.context("putting the copy in its place")
}

/// Drops the schemas a copy was being put together in.
async fn clear_away(connection: &mut PgConnection) -> Result<()> {
    for schema in Service::ALL.iter().filter_map(|service| service.schema()) {
        sqlx::query(AssertSqlSafe(format!("DROP SCHEMA IF EXISTS {} CASCADE", quoted(&incoming(schema)))))
            .execute(&mut *connection)
            .await
            .with_context(|| format!("clearing away the unfinished {schema} schema"))?;
    }
    Ok(())
}
