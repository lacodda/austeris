//! Whether the books hold together, asked of all of them at once.
//!
//! The database holds every write to the rule as it commits. This asks about
//! what is already there: rows put in with the rule out of the way, as a
//! restore puts them, and books someone wants checked.
//!
//! About every person's books together, and saying nothing of whose: these are
//! an operator's questions, not a person's.

use std::fmt;

use anyhow::{Context, Result};
use austeris_common::freshness::DAILY_RATE_DAYS;
use chrono::NaiveDate;
use rust_decimal::Decimal;
use sqlx::PgPool;
use uuid::Uuid;

/// An entry whose lines do not cancel out in a currency.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Unbalanced {
    /// The entry.
    pub entry_id: Uuid,
    /// The currency its lines do not balance in.
    pub currency: String,
    /// What they sum to instead of nothing.
    pub total: Decimal,
}

impl fmt::Display for Unbalanced {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "entry {} does not balance in {}: the lines sum to {}",
            self.entry_id,
            self.currency,
            self.total.normalize()
        )
    }
}

/// The entries that do not balance: none, in books only austeris has written.
///
/// The first twenty - enough to look into, and as good as all of them for
/// saying that something is wrong.
///
/// # Errors
///
/// Returns an error when the database cannot be read.
pub async fn unbalanced(pool: &PgPool) -> Result<Vec<Unbalanced>> {
    sqlx::query_as(
        "SELECT entry_id, currency, sum(amount) AS total
           FROM entry_lines
          GROUP BY entry_id, currency
         HAVING sum(amount) <> 0
          ORDER BY entry_id, currency
          LIMIT 20",
    )
    .fetch_all(pool)
    .await
    .context("checking that every entry balances")
}

/// A currency money is kept in, and how old the newest rate for it is.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct RateBehind {
    /// The currency.
    pub currency: String,
    /// The day of its newest rate; absent when there has never been one.
    pub newest: Option<NaiveDate>,
}

/// The currencies whose rates have fallen behind, of those that need one: money
/// kept beside money in another currency. A total across the two uses an old
/// rate then, or leaves the money out and says so.
///
/// # Errors
///
/// Returns an error when the database cannot be read.
pub async fn rates_behind(pool: &PgPool, today: NaiveDate) -> Result<Vec<RateBehind>> {
    sqlx::query_as(
        "WITH several AS (
             SELECT owner_id FROM accounts WHERE closed_at IS NULL
              GROUP BY owner_id HAVING count(DISTINCT currency) > 1
         ), kept AS (
             SELECT DISTINCT currency FROM accounts WHERE closed_at IS NULL AND owner_id IN (SELECT owner_id FROM several)
         )
         SELECT kept.currency, max(r.on_date) AS newest
           FROM kept
           LEFT JOIN exchange_rates r ON kept.currency IN (r.base_currency, r.quote_currency) AND r.on_date <= $1
          GROUP BY kept.currency
         HAVING coalesce(max(r.on_date) < $1 - $2::int, true)
          ORDER BY kept.currency",
    )
    .bind(today)
    .bind(i32::try_from(DAILY_RATE_DAYS).unwrap_or(i32::MAX))
    .fetch_all(pool)
    .await
    .context("reading how old the rates are")
}
