//! Taking a copy: every schema as it stood at one moment.

use std::io::Write;

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use sqlx::{AssertSqlSafe, Connection, PgConnection};

use super::catalogue::{self, quoted};
use super::file::{Counts, Header, Writer};

/// Rows read at a time.
const ROWS: u32 = 500;

/// Writes the installation to `out`, and says what was written.
///
/// One transaction that sees the database as it was when it began, so an entry
/// recorded meanwhile is in the copy whole or not at all - across every
/// schema, which nothing else in austeris reads at once.
///
/// # Errors
///
/// When there is no austeris in the database, it cannot be read, or the copy
/// cannot be written.
pub async fn write<W: Write>(connection: &mut PgConnection, out: W, taken_at: DateTime<Utc>) -> Result<(W, Header, Counts)> {
    let mut snapshot = connection
        .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .await
        .context("starting to read the database")?;
    // An instant is written with its offset; the same one in every copy.
    sqlx::query("SET LOCAL TIME ZONE 'UTC'")
        .execute(&mut *snapshot)
        .await
        .context("setting the time zone")?;

    let versions = catalogue::versions(&mut snapshot).await?;
    if versions.is_empty() {
        bail!("there is no austeris in this database: nothing to copy");
    }
    let header = Header::new(versions, taken_at);
    let mut writer = Writer::begin(out, &header)?;

    for schema in header.schemas.keys() {
        for table in catalogue::tables(&mut snapshot, schema, schema).await? {
            let name = format!("{schema}.{}", table.name);
            writer.table(&name);

            // A cursor rather than one answer: a table is read in pieces the
            // machine can hold, and one of files a file at a time.
            sqlx::query(AssertSqlSafe(format!("DECLARE copied NO SCROLL CURSOR FOR {}", table.reading(schema))))
                .execute(&mut *snapshot)
                .await
                .with_context(|| format!("reading {name}"))?;
            let fetch = format!("FETCH {} FROM copied", if table.holds_files() { 1 } else { ROWS });
            loop {
                let rows: Vec<String> = sqlx::query_scalar(AssertSqlSafe(fetch.clone()))
                    .fetch_all(&mut *snapshot)
                    .await
                    .with_context(|| format!("reading {name}"))?;
                if rows.is_empty() {
                    break;
                }
                for row in rows {
                    writer.row(&name, &row)?;
                }
            }
            sqlx::query("CLOSE copied")
                .execute(&mut *snapshot)
                .await
                .with_context(|| format!("reading {name}"))?;
        }
    }

    let (out, rows) = writer.finish()?;
    snapshot.rollback().await.context("letting go of the database")?;
    Ok((out, header, rows))
}

/// Whether anybody has anything here, and how much: people and entries, which
/// is how a person knows their own books. `None` for a database with nothing
/// in it - no austeris, or one that has only just made its tables.
///
/// # Errors
///
/// When the database cannot be read.
pub async fn holds(connection: &mut PgConnection) -> Result<Option<String>> {
    let versions = catalogue::versions(connection).await?;
    let mut anything = false;
    let mut said = Vec::new();
    for schema in versions.keys() {
        for table in catalogue::tables(connection, schema, schema).await? {
            let from = format!("{}.{}", quoted(schema), quoted(&table.name));
            let counted = match (schema.as_str(), table.name.as_str()) {
                ("identity", "users") => Some("people"),
                ("ledger", "entries") => Some("entries"),
                _ => None,
            };
            if let Some(what) = counted {
                let rows: i64 = sqlx::query_scalar(AssertSqlSafe(format!("SELECT count(*) FROM {from}")))
                    .fetch_one(&mut *connection)
                    .await
                    .with_context(|| format!("counting {from}"))?;
                anything |= rows > 0;
                said.push(format!("{rows} {what}"));
            } else if !anything {
                anything = sqlx::query_scalar(AssertSqlSafe(format!("SELECT EXISTS (SELECT 1 FROM {from})")))
                    .fetch_one(&mut *connection)
                    .await
                    .with_context(|| format!("looking into {from}"))?;
            }
        }
    }
    Ok(anything.then(|| said.join(", ")))
}
