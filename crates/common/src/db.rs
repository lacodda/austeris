//! The database pool, scoped to one service's schema.
//!
//! Services share a PostgreSQL instance and own a schema each (ADR 0001). The
//! schema is chosen by setting `search_path` on every connection through the
//! libpq `options` parameter. The 2025 compose file used `?currentSchema=`,
//! which is JDBC syntax — PostgreSQL ignores it, and every service was in fact
//! writing to `public`.

use anyhow::{Context, Result, bail};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::{Connection, PgConnection, PgPool};

use crate::config::Config;

/// The name every austeris connection gives the database.
///
/// What the database knows the service by. The ledger's history of an entry
/// records a write from any other connection as one from outside austeris,
/// and refuses one from this name that does not say whose it is
/// ([`crate::Actor`]) - a path of the service that forgot to is a fault, not
/// an outside write.
pub const APPLICATION_NAME: &str = "austeris";

/// Opens a pool whose every connection resolves unqualified names in `schema`.
///
/// The schema itself is created here, not by a migration: a migration runs
/// inside the schema it is supposed to create.
///
/// # Errors
///
/// Returns an error when the URL does not parse, the database is unreachable,
/// or the schema cannot be created.
pub async fn connect(config: &Config, schema: &str) -> Result<PgPool> {
    debug_assert!(is_bare_identifier(schema), "schema names are compile-time constants, not user input");

    let options = options(config)?.options([("search_path", schema)]).application_name(APPLICATION_NAME);

    let pool = PgPoolOptions::new()
        .max_connections(config.max_connections)
        .acquire_timeout(config.acquire_timeout)
        .connect_with(options)
        .await
        .with_context(|| format!("connecting to the database for schema `{schema}`"))?;

    // `search_path` points at a schema that need not exist yet; the first
    // migration would then fail with "no schema has been selected to create in".
    // Audited: `schema` is a crate-internal literal, checked above to be a bare
    // identifier. sqlx 0.9 requires the assertion to be explicit.
    sqlx::query(sqlx::AssertSqlSafe(format!("CREATE SCHEMA IF NOT EXISTS \"{schema}\"")))
        .execute(&pool)
        .await
        .with_context(|| format!("creating schema `{schema}`"))?;

    Ok(pool)
}

/// Opens one connection that belongs to no service and names every table by its
/// schema: for what looks at an installation as a whole - a copy of it, and
/// putting one back.
///
/// A service never uses this: it owns one schema and asks its peers about the
/// rest (ADR 0001). `name` is what the database lists the connection as, apart
/// from [`APPLICATION_NAME`], which is a service at work.
///
/// # Errors
///
/// Returns an error when the URL does not parse or the database is
/// unreachable.
pub async fn connection(config: &Config, name: &str) -> Result<PgConnection> {
    let options = options(config)?.application_name(name);
    match tokio::time::timeout(config.acquire_timeout, PgConnection::connect_with(&options)).await {
        Ok(connected) => connected.context("connecting to the database"),
        Err(_) => bail!("the database did not answer in {} seconds", config.acquire_timeout.as_secs()),
    }
}

/// Where the database is, as the environment says it.
fn options(config: &Config) -> Result<PgConnectOptions> {
    config
        .database_url()?
        .parse()
        .context("AUSTERIS_DATABASE_URL is not a valid PostgreSQL connection string")
}

/// Whether a name is safe to interpolate into DDL.
///
/// Schema names in this codebase are literals, never user input; this only
/// keeps a future careless caller from turning a literal into a variable.
fn is_bare_identifier(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

#[cfg(test)]
mod tests {
    use super::is_bare_identifier;

    #[test]
    fn accepts_the_schema_names_services_use() {
        assert!(is_bare_identifier("ledger"));
        assert!(is_bare_identifier("market_v2"));
    }

    #[test]
    fn rejects_anything_that_would_need_quoting() {
        assert!(!is_bare_identifier(""));
        assert!(!is_bare_identifier("Ledger"));
        assert!(!is_bare_identifier("ledger\"; drop schema public --"));
    }
}
