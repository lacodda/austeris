//! Reading and writing this service's schema.

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

use crate::model::{Instrument, Kind, Price, SourceBinding};

/// Every instrument, newest first.
///
/// # Errors
///
/// Returns an error when the query fails.
pub async fn instruments(pool: &PgPool) -> Result<Vec<Instrument>> {
    sqlx::query_as("SELECT id, kind, symbol, name, decimals FROM instruments ORDER BY kind, upper(symbol)")
        .fetch_all(pool)
        .await
        .context("listing instruments")
}

/// One instrument by id.
///
/// # Errors
///
/// Returns an error when the query fails.
pub async fn instrument(pool: &PgPool, id: Uuid) -> Result<Option<Instrument>> {
    sqlx::query_as("SELECT id, kind, symbol, name, decimals FROM instruments WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
        .context("reading an instrument")
}

/// The instruments named, in no particular order; an id nobody knows is left
/// out.
///
/// # Errors
///
/// Returns an error when the query fails.
pub async fn instruments_named(pool: &PgPool, ids: &[Uuid]) -> Result<Vec<Instrument>> {
    sqlx::query_as("SELECT id, kind, symbol, name, decimals FROM instruments WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await
        .context("reading instruments")
}

/// Creates an instrument, or returns the one already there.
///
/// Idempotent on purpose: a sync that runs twice must not create a second BTC,
/// and an operator adding one by hand should not have to check first.
///
/// # Errors
///
/// Returns an error when the insert fails.
pub async fn upsert_instrument(pool: &PgPool, kind: Kind, symbol: &str, name: &str, decimals: Option<i32>) -> Result<Instrument> {
    sqlx::query_as(
        "INSERT INTO instruments (kind, symbol, name, decimals) VALUES ($1, $2, $3, $4)
         ON CONFLICT (kind, upper(symbol))
         DO UPDATE SET name = EXCLUDED.name, decimals = EXCLUDED.decimals, updated_at = now()
         RETURNING id, kind, symbol, name, decimals",
    )
    .bind(kind)
    .bind(symbol)
    .bind(name)
    .bind(decimals)
    .fetch_one(pool)
    .await
    .context("creating an instrument")
}

/// Points a source at an instrument, replacing any earlier binding to it.
///
/// # Errors
///
/// Returns an error when the insert fails.
pub async fn bind_source(pool: &PgPool, instrument_id: Uuid, source: &str, external_id: &str, priority: i32) -> Result<()> {
    sqlx::query(
        "INSERT INTO instrument_sources (instrument_id, source, external_id, priority) VALUES ($1, $2, $3, $4)
         ON CONFLICT (instrument_id, source) DO UPDATE SET external_id = EXCLUDED.external_id, priority = EXCLUDED.priority",
    )
    .bind(instrument_id)
    .bind(source)
    .bind(external_id)
    .bind(priority)
    .execute(pool)
    .await
    .context("binding a source to an instrument")?;
    Ok(())
}

/// Every binding a source holds, so it can be asked for all of them at once.
///
/// # Errors
///
/// Returns an error when the query fails.
pub async fn bindings_for(pool: &PgPool, source: &str) -> Result<Vec<SourceBinding>> {
    sqlx::query_as("SELECT instrument_id, source, external_id, priority FROM instrument_sources WHERE source = $1")
        .bind(source)
        .fetch_all(pool)
        .await
        .context("listing a source's instruments")
}

/// Records an observed price.
///
/// Two sources may report the same instant; both rows are kept, because which
/// one is preferred is a question about priority, answered at read time.
///
/// # Errors
///
/// Returns an error when the insert fails.
pub async fn record_price(
    pool: &PgPool,
    instrument_id: Uuid,
    quote_currency: &str,
    observed_at: DateTime<Utc>,
    price: rust_decimal::Decimal,
    source: &str,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO prices (instrument_id, quote_currency, observed_at, price, source) VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT (instrument_id, quote_currency, observed_at, source) DO UPDATE SET price = EXCLUDED.price",
    )
    .bind(instrument_id)
    .bind(quote_currency)
    .bind(observed_at)
    .bind(price)
    .bind(source)
    .execute(pool)
    .await
    .context("recording a price")?;
    Ok(())
}

/// A price about to be recorded with others.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Observation {
    /// What was priced.
    pub instrument_id: Uuid,
    /// What it is quoted in.
    pub quote_currency: String,
    /// When it was observed.
    pub observed_at: DateTime<Utc>,
    /// The price.
    pub price: rust_decimal::Decimal,
}

/// Records several prices under one source, all or none. An observation
/// already recorded - the same instrument, currency, moment and source - takes
/// the price given now; of two such in one call, the later one counts.
///
/// # Errors
///
/// Returns an error when the insert fails.
pub async fn record_prices(pool: &PgPool, observations: &[Observation], source: &str) -> Result<usize> {
    // One row per key: an upsert touching the same row twice in one statement
    // is refused by PostgreSQL, so the duplicates are settled here, the later
    // one winning as it would have in two calls.
    let mut unique: std::collections::BTreeMap<(Uuid, &str, DateTime<Utc>), rust_decimal::Decimal> = std::collections::BTreeMap::new();
    for observation in observations {
        unique.insert(
            (observation.instrument_id, observation.quote_currency.as_str(), observation.observed_at),
            observation.price,
        );
    }
    let (mut ids, mut currencies, mut moments, mut prices) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for ((id, currency, at), price) in &unique {
        ids.push(*id);
        currencies.push((*currency).to_owned());
        moments.push(*at);
        prices.push(*price);
    }
    sqlx::query(
        "INSERT INTO prices (instrument_id, quote_currency, observed_at, price, source)
         SELECT id, currency, at, price, $5
           FROM UNNEST($1::uuid[], $2::text[], $3::timestamptz[], $4::numeric[]) AS given (id, currency, at, price)
         ON CONFLICT (instrument_id, quote_currency, observed_at, source) DO UPDATE SET price = EXCLUDED.price",
    )
    .bind(&ids)
    .bind(&currencies)
    .bind(&moments)
    .bind(&prices)
    .bind(source)
    .execute(pool)
    .await
    .context("recording prices")?;
    Ok(unique.len())
}

/// The price of an instrument at an instant, from the highest-priority source
/// that has one.
///
/// "At" means "as of": the newest observation not after the instant asked
/// about. A price is a fact about a moment that has already happened, so
/// answering with a later one would be answering a different question.
///
/// # Errors
///
/// Returns an error when the query fails.
pub async fn price_at(pool: &PgPool, instrument_id: Uuid, quote_currency: &str, at: DateTime<Utc>) -> Result<Option<Price>> {
    // The join to `instrument_sources` is what makes priority mean something:
    // when two sources have a price, the one the operator ranked first wins.
    // `LEFT JOIN` so a price from a source no longer bound is still readable -
    // history must not vanish because a binding was removed today.
    sqlx::query_as(
        "SELECT p.instrument_id, p.quote_currency, p.observed_at, p.price, p.source
         FROM prices p
         LEFT JOIN instrument_sources s ON s.instrument_id = p.instrument_id AND s.source = p.source
         WHERE p.instrument_id = $1 AND p.quote_currency = $2 AND p.observed_at <= $3
         ORDER BY p.observed_at DESC, COALESCE(s.priority, 2147483647) ASC, p.source ASC
         LIMIT 1",
    )
    .bind(instrument_id)
    .bind(quote_currency)
    .bind(at)
    .fetch_optional(pool)
    .await
    .context("reading a price")
}

/// The latest price of each of several instruments, in one query, with the
/// kind of each - which is what decides whether that price is still current.
///
/// # Errors
///
/// Returns an error when the query fails.
pub async fn latest_prices(pool: &PgPool, instrument_ids: &[Uuid], quote_currency: &str) -> Result<Vec<(Price, Kind)>> {
    // `DISTINCT ON` keeps the first row per instrument in the given order,
    // which is the newest observation from the best-ranked source - the same
    // rule `price_at` applies, expressed once for a batch.
    let rows: Vec<(Uuid, String, DateTime<Utc>, rust_decimal::Decimal, String, Kind)> = sqlx::query_as(
        "SELECT DISTINCT ON (p.instrument_id)
                p.instrument_id, p.quote_currency, p.observed_at, p.price, p.source, i.kind
         FROM prices p
         JOIN instruments i ON i.id = p.instrument_id
         LEFT JOIN instrument_sources s ON s.instrument_id = p.instrument_id AND s.source = p.source
         WHERE p.instrument_id = ANY($1) AND p.quote_currency = $2
         ORDER BY p.instrument_id, p.observed_at DESC, COALESCE(s.priority, 2147483647) ASC, p.source ASC",
    )
    .bind(instrument_ids)
    .bind(quote_currency)
    .fetch_all(pool)
    .await
    .context("reading the latest prices")?;

    Ok(rows
        .into_iter()
        .map(|(instrument_id, quote_currency, observed_at, price, source, kind)| {
            (
                Price {
                    instrument_id,
                    quote_currency,
                    observed_at,
                    price,
                    source,
                },
                kind,
            )
        })
        .collect())
}

/// The newest observation a source has recorded, of anything.
///
/// # Errors
///
/// Returns an error when the query fails.
pub async fn last_observed(pool: &PgPool, source: &str) -> Result<Option<DateTime<Utc>>> {
    sqlx::query_scalar("SELECT max(observed_at) FROM prices WHERE source = $1")
        .bind(source)
        .fetch_one(pool)
        .await
        .context("reading when a source last answered")
}

/// Every observation for an instrument in a window, oldest first.
///
/// # Errors
///
/// Returns an error when the query fails.
pub async fn price_history(pool: &PgPool, instrument_id: Uuid, quote_currency: &str, from: DateTime<Utc>, to: DateTime<Utc>) -> Result<Vec<Price>> {
    sqlx::query_as(
        "SELECT instrument_id, quote_currency, observed_at, price, source
         FROM prices
         WHERE instrument_id = $1 AND quote_currency = $2 AND observed_at >= $3 AND observed_at <= $4
         ORDER BY observed_at ASC, source ASC",
    )
    .bind(instrument_id)
    .bind(quote_currency)
    .bind(from)
    .bind(to)
    .fetch_all(pool)
    .await
    .context("reading a price history")
}

/// What a crypto instrument closed at on a day: the last price observed before
/// the day ended, in UTC - the day a crypto market closes on.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Close {
    /// The instrument's ticker, which is also the currency code an account in
    /// it is kept in: `BTC`, `USDT`.
    pub symbol: String,
    /// What it is quoted in.
    pub quote_currency: String,
    /// The day it closed.
    pub on_date: chrono::NaiveDate,
    /// The last price of that day.
    pub price: rust_decimal::Decimal,
    /// Who said it.
    pub source: String,
}

/// The close of every crypto instrument on every day from `from` up to the day
/// before `until`, oldest first; every day with prices when `from` is `None`.
///
/// The best-ranked source's last observation of the day, by the rule
/// [`price_at`] applies. Only days that have ended: today's last price is not
/// a close until midnight.
///
/// # Errors
///
/// Returns an error when the query fails.
pub async fn crypto_closes(pool: &PgPool, from: Option<chrono::NaiveDate>, until: chrono::NaiveDate) -> Result<Vec<Close>> {
    sqlx::query_as(
        "SELECT DISTINCT ON (p.instrument_id, p.quote_currency, (p.observed_at AT TIME ZONE 'UTC')::date)
                i.symbol, p.quote_currency, (p.observed_at AT TIME ZONE 'UTC')::date AS on_date, p.price, p.source
           FROM prices p
           JOIN instruments i ON i.id = p.instrument_id
           LEFT JOIN instrument_sources s ON s.instrument_id = p.instrument_id AND s.source = p.source
          WHERE i.kind = 'crypto'
            AND ($1::date IS NULL OR p.observed_at >= ($1::date)::timestamp AT TIME ZONE 'UTC')
            AND p.observed_at < ($2::date)::timestamp AT TIME ZONE 'UTC'
          ORDER BY p.instrument_id, p.quote_currency, (p.observed_at AT TIME ZONE 'UTC')::date,
                   p.observed_at DESC, COALESCE(s.priority, 2147483647) ASC, p.source ASC",
    )
    .bind(from)
    .bind(until)
    .fetch_all(pool)
    .await
    .context("reading the days crypto closed at")
}
