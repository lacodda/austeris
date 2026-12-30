//! What there is to copy, read from the database itself.
//!
//! No list of tables is written down anywhere: a list is the shape that grows
//! a hole the day somebody adds a table and reads only the file they are
//! working in. What is *not* copied is written down instead ([`LEFT_OUT`]),
//! with the reason beside it.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, bail};
use sqlx::{AssertSqlSafe, PgConnection};

use crate::service::Service;

/// Tables a copy does not carry.
///
/// Who is signed in, and who has been mistyping a password: neither outlives
/// the installation it was about. A session ended since the copy was taken
/// would be good again once the copy is back, so nobody's is carried, and
/// everybody signs in anew.
pub const LEFT_OUT: &[(&str, &str)] = &[("identity", "sessions"), ("identity", "login_failures")];

/// One table and how its rows travel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Table {
    /// Its name inside its schema.
    pub name: String,
    /// Its columns, except those the database derives from the others.
    pub columns: Vec<Column>,
    /// The columns of its primary key, which its rows are written in the order
    /// of: two copies of the same books are the same, line for line.
    key: Vec<String>,
    /// Whether its rows point at one another, as a category at its parent.
    pub refers_to_itself: bool,
}

/// One column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    /// Its name.
    pub name: String,
    kind: Kind,
}

/// How a column's value is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// As text: a JSON number is a float to most readers (ADR 0004).
    Decimal,
    /// As base64.
    Bytes,
    /// As PostgreSQL writes it in JSON.
    Plain,
}

impl Table {
    /// Whether it holds files: rows of megabytes rather than of a line.
    pub fn holds_files(&self) -> bool {
        self.columns.iter().any(|column| column.kind == Kind::Bytes)
    }

    /// The statement reading every row as one JSON object in text.
    pub fn reading(&self, schema: &str) -> String {
        let columns: Vec<String> = self
            .columns
            .iter()
            .map(|column| {
                let name = quoted(&column.name);
                match column.kind {
                    Kind::Decimal => format!("trim_scale(t.{name})::text AS {name}"),
                    Kind::Bytes => format!("translate(encode(t.{name}, 'base64'), E'\\n', '') AS {name}"),
                    Kind::Plain => format!("t.{name}"),
                }
            })
            .collect();
        let key: Vec<String> = self.key.iter().map(|column| format!("t.{}", quoted(column))).collect();
        let order = if key.is_empty() {
            String::new()
        } else {
            format!(" ORDER BY {}", key.join(", "))
        };
        format!(
            "SELECT row_to_json(r)::text FROM (SELECT {} FROM {}.{} AS t{order}) AS r",
            columns.join(", "),
            quoted(schema),
            quoted(&self.name)
        )
    }

    /// The statement writing the rows given as one JSON array in text.
    pub fn writing(&self, schema: &str) -> String {
        let table = format!("{}.{}", quoted(schema), quoted(&self.name));
        let columns: Vec<String> = self.columns.iter().map(|column| quoted(&column.name)).collect();
        let values: Vec<String> = self
            .columns
            .iter()
            .map(|column| {
                let name = quoted(&column.name);
                match column.kind {
                    // Read as `bytea`, base64 is its own letters: nothing in
                    // it is an escape.
                    Kind::Bytes => format!("decode(convert_from(r.{name}, 'UTF8'), 'base64')"),
                    Kind::Decimal | Kind::Plain => format!("r.{name}"),
                }
            })
            .collect();
        // The ids an identity column handed out are the ones the rest of the
        // rows know them by.
        format!(
            "INSERT INTO {table} ({}) OVERRIDING SYSTEM VALUE SELECT {} FROM json_populate_recordset(NULL::{table}, ($1::text)::json) AS r",
            columns.join(", "),
            values.join(", ")
        )
    }
}

/// A name as SQL takes it, whatever is in it.
pub fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// The version each schema in the database is at: the newest migration
/// applied, for every service that has been here.
///
/// # Errors
///
/// When the database cannot be read.
pub async fn versions(connection: &mut PgConnection) -> Result<BTreeMap<String, i64>> {
    let mut versions = BTreeMap::new();
    for schema in Service::ALL.iter().filter_map(|service| service.schema()) {
        let migrated: bool = sqlx::query_scalar("SELECT to_regclass($1) IS NOT NULL")
            .bind(format!("{}._sqlx_migrations", quoted(schema)))
            .fetch_one(&mut *connection)
            .await
            .with_context(|| format!("looking for the {schema} schema"))?;
        if !migrated {
            continue;
        }
        let version: Option<i64> = sqlx::query_scalar(AssertSqlSafe(format!(
            "SELECT max(version) FROM {}._sqlx_migrations WHERE success",
            quoted(schema)
        )))
        .fetch_one(&mut *connection)
        .await
        .with_context(|| format!("reading the version of the {schema} schema"))?;
        if let Some(version) = version {
            versions.insert(schema.to_owned(), version);
        }
    }
    Ok(versions)
}

/// Every table a copy carries from a schema, each after the ones it points at.
///
/// `schema` is where to look; `service` is whose tables they are, which is not
/// the same name while a copy is being put back.
///
/// # Errors
///
/// When the database cannot be read, or two tables point at each other - which
/// no order can solve, and no schema of austeris does.
pub async fn tables(connection: &mut PgConnection, schema: &str, service: &str) -> Result<Vec<Table>> {
    let columns: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT c.relname::text, a.attname::text, t.typname::text
           FROM pg_class c
           JOIN pg_namespace n ON n.oid = c.relnamespace
           JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped AND a.attgenerated = ''
           JOIN pg_type t ON t.oid = a.atttypid
          WHERE n.nspname = $1 AND c.relkind IN ('r', 'p') AND c.relname <> '_sqlx_migrations'
          ORDER BY c.relname, a.attnum",
    )
    .bind(schema)
    .fetch_all(&mut *connection)
    .await
    .with_context(|| format!("reading the tables of {service}"))?;

    let keys: Vec<(String, String)> = sqlx::query_as(
        "SELECT c.relname::text, a.attname::text
           FROM pg_index i
           JOIN pg_class c ON c.oid = i.indrelid
           JOIN pg_namespace n ON n.oid = c.relnamespace
          CROSS JOIN LATERAL unnest(i.indkey::int2[]) WITH ORDINALITY AS k(attnum, position)
           JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum = k.attnum
          WHERE i.indisprimary AND n.nspname = $1
          ORDER BY c.relname, k.position",
    )
    .bind(schema)
    .fetch_all(&mut *connection)
    .await
    .with_context(|| format!("reading the keys of {service}"))?;

    let references: Vec<(String, String)> = sqlx::query_as(
        "SELECT child.relname::text, parent.relname::text
           FROM pg_constraint k
           JOIN pg_class child ON child.oid = k.conrelid
           JOIN pg_class parent ON parent.oid = k.confrelid
           JOIN pg_namespace n ON n.oid = child.relnamespace
          WHERE k.contype = 'f' AND n.nspname = $1",
    )
    .bind(schema)
    .fetch_all(&mut *connection)
    .await
    .with_context(|| format!("reading what the tables of {service} point at"))?;

    let mut found: BTreeMap<String, Table> = BTreeMap::new();
    for (table, column, kind) in columns {
        if LEFT_OUT.contains(&(service, table.as_str())) {
            continue;
        }
        let kind = match kind.as_str() {
            "numeric" => Kind::Decimal,
            "bytea" => Kind::Bytes,
            _ => Kind::Plain,
        };
        found
            .entry(table.clone())
            .or_insert_with(|| Table {
                key: keys.iter().filter(|(of, _)| *of == table).map(|(_, column)| column.clone()).collect(),
                refers_to_itself: references.contains(&(table.clone(), table.clone())),
                name: table,
                columns: Vec::new(),
            })
            .columns
            .push(Column { name: column, kind });
    }
    in_order(found, &references).with_context(|| format!("ordering the tables of {service}"))
}

/// The tables, each after the ones it points at; by name where it does not
/// matter, so the order is the same every time.
fn in_order(mut tables: BTreeMap<String, Table>, references: &[(String, String)]) -> Result<Vec<Table>> {
    let mut placed = BTreeSet::new();
    let mut ordered = Vec::with_capacity(tables.len());
    while !tables.is_empty() {
        let next = tables
            .keys()
            .find(|table| {
                references
                    .iter()
                    .filter(|(child, parent)| child == *table && parent != *table)
                    .all(|(_, parent)| placed.contains(parent))
            })
            .cloned();
        let Some(next) = next else {
            bail!("these point at one another: {}", tables.into_keys().collect::<Vec<_>>().join(", "));
        };
        ordered.extend(tables.remove(&next));
        placed.insert(next);
    }
    Ok(ordered)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::{Column, Kind, Table, in_order};

    fn table(name: &str) -> (String, Table) {
        let table = Table {
            name: name.to_owned(),
            columns: Vec::new(),
            key: Vec::new(),
            refers_to_itself: false,
        };
        (name.to_owned(), table)
    }

    fn ordered(tables: &[&str], references: &[(&str, &str)]) -> Result<Vec<String>, String> {
        let tables: BTreeMap<_, _> = tables.iter().map(|name| table(name)).collect();
        let references: Vec<_> = references.iter().map(|(a, b)| ((*a).to_owned(), (*b).to_owned())).collect();
        in_order(tables, &references)
            .map(|tables| tables.into_iter().map(|table| table.name).collect())
            .map_err(|error| error.to_string())
    }

    #[test]
    fn a_table_comes_after_everything_it_points_at() {
        let order = ordered(
            &["accounts", "categories", "entries", "lines"],
            &[
                ("categories", "categories"),
                ("lines", "entries"),
                ("lines", "categories"),
                ("entries", "accounts"),
                // A name sorted before what it points at.
                ("accounts", "categories"),
            ],
        );
        assert_eq!(order.expect("an order"), ["categories", "accounts", "entries", "lines"]);
    }

    #[test]
    fn two_tables_that_point_at_each_other_are_said_rather_than_looped_over() {
        let refused = ordered(&["a", "b", "c"], &[("a", "b"), ("b", "a")]).expect_err("no order");
        assert!(refused.contains("a, b"), "{refused}");
    }

    #[test]
    fn money_travels_as_text_and_a_file_as_base64() {
        let column = |name: &str, kind| Column { name: name.to_owned(), kind };
        let table = Table {
            name: "attachments".to_owned(),
            columns: vec![column("id", Kind::Plain), column("amount", Kind::Decimal), column("content", Kind::Bytes)],
            key: vec!["id".to_owned()],
            refers_to_itself: false,
        };
        assert!(table.holds_files());
        assert_eq!(
            table.reading("ledger"),
            "SELECT row_to_json(r)::text FROM (SELECT t.\"id\", trim_scale(t.\"amount\")::text AS \"amount\", \
             translate(encode(t.\"content\", 'base64'), E'\\n', '') AS \"content\" FROM \"ledger\".\"attachments\" AS t ORDER BY t.\"id\") AS r"
        );
    }
}
