//! Reading and writing this service's schema.

use anyhow::{Context, Result};
use chrono::NaiveDate;
use rust_decimal::Decimal;
use sqlx::PgPool;
use uuid::Uuid;

use crate::model::{Bill, Worth};

/// A person this service keeps a history for, and the currency they read
/// their money in.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Person {
    /// Who.
    pub owner_id: Uuid,
    /// Their currency.
    pub currency: String,
    /// Whether they chose it.
    pub chosen: bool,
}

/// One person, when they have been here.
///
/// # Errors
///
/// Returns an error when the query fails.
pub async fn person(pool: &PgPool, owner_id: Uuid) -> Result<Option<Person>> {
    sqlx::query_as("SELECT owner_id, currency, chosen FROM people WHERE owner_id = $1")
        .bind(owner_id)
        .fetch_optional(pool)
        .await
        .context("reading a person")
}

/// Everyone this service keeps a history for.
///
/// # Errors
///
/// Returns an error when the query fails.
pub async fn people(pool: &PgPool) -> Result<Vec<Person>> {
    sqlx::query_as("SELECT owner_id, currency, chosen FROM people ORDER BY created_at, owner_id")
        .fetch_all(pool)
        .await
        .context("listing people")
}

/// Records a person the first time they come, reading their money in
/// `currency` until they choose; `true` when they were new.
///
/// # Errors
///
/// Returns an error when the write fails.
pub async fn welcome(pool: &PgPool, owner_id: Uuid, currency: &str) -> Result<bool> {
    let inserted = sqlx::query("INSERT INTO people (owner_id, currency) VALUES ($1, $2) ON CONFLICT (owner_id) DO NOTHING")
        .bind(owner_id)
        .bind(currency)
        .execute(pool)
        .await
        .context("recording a person")?;
    Ok(inserted.rows_affected() > 0)
}

/// Sets the currency a person reads their money in, as their choice. Their
/// history in another currency is forgotten, to be worked out again in this
/// one: one history, in one currency. `true` when it changed.
///
/// # Errors
///
/// Returns an error when the write fails.
pub async fn choose_currency(pool: &PgPool, owner_id: Uuid, currency: &str) -> Result<bool> {
    let mut transaction = pool.begin().await.context("opening a transaction")?;
    let before: Option<String> = sqlx::query_scalar("SELECT currency FROM people WHERE owner_id = $1 FOR UPDATE")
        .bind(owner_id)
        .fetch_optional(&mut *transaction)
        .await
        .context("reading a person's currency")?;
    sqlx::query(
        "INSERT INTO people (owner_id, currency, chosen) VALUES ($1, $2, true)
         ON CONFLICT (owner_id) DO UPDATE SET currency = EXCLUDED.currency, chosen = true, updated_at = now()",
    )
    .bind(owner_id)
    .bind(currency)
    .execute(&mut *transaction)
    .await
    .context("choosing a currency")?;
    let changed = before.as_deref() != Some(currency);
    if changed {
        sqlx::query("DELETE FROM worth_days WHERE owner_id = $1")
            .bind(owner_id)
            .execute(&mut *transaction)
            .await
            .context("forgetting a history in another currency")?;
    }
    transaction.commit().await.context("choosing a currency")?;
    Ok(changed)
}

/// The days of a person's history already worked out, from `from` on.
///
/// # Errors
///
/// Returns an error when the query fails.
pub async fn worked_out(pool: &PgPool, owner_id: Uuid, currency: &str, from: NaiveDate) -> Result<Vec<NaiveDate>> {
    sqlx::query_scalar("SELECT on_date FROM worth_days WHERE owner_id = $1 AND currency = $2 AND on_date >= $3 ORDER BY on_date")
        .bind(owner_id)
        .bind(currency)
        .bind(from)
        .fetch_all(pool)
        .await
        .context("reading which days are worked out")
}

/// Keeps what a person had at the end of a day, over whatever was kept for it.
///
/// # Errors
///
/// Returns an error when the write fails.
pub async fn keep_day(pool: &PgPool, owner_id: Uuid, worth: &Worth) -> Result<()> {
    sqlx::query(
        "INSERT INTO worth_days (owner_id, on_date, currency, assets, liabilities, left_out) VALUES ($1, $2, $3, $4, $5, $6)
         ON CONFLICT (owner_id, on_date) DO UPDATE
            SET currency = EXCLUDED.currency, assets = EXCLUDED.assets, liabilities = EXCLUDED.liabilities,
                left_out = EXCLUDED.left_out, taken_at = now()",
    )
    .bind(owner_id)
    .bind(worth.on)
    .bind(&worth.currency)
    .bind(worth.assets)
    .bind(worth.liabilities)
    .bind(&worth.left_out)
    .execute(pool)
    .await
    .context("keeping a day's worth")?;
    Ok(())
}

/// Forgets the days of a person's history before `from`, or in a currency
/// other than theirs: days their books no longer reach.
///
/// # Errors
///
/// Returns an error when the write fails.
pub async fn forget_before(pool: &PgPool, owner_id: Uuid, currency: &str, from: NaiveDate) -> Result<()> {
    sqlx::query("DELETE FROM worth_days WHERE owner_id = $1 AND (on_date < $2 OR currency <> $3)")
        .bind(owner_id)
        .bind(from)
        .bind(currency)
        .execute(pool)
        .await
        .context("forgetting days the books no longer reach")?;
    Ok(())
}

/// What a person had on each day from `from` to `to`, in `currency`.
///
/// # Errors
///
/// Returns an error when the query fails.
pub async fn history(pool: &PgPool, owner_id: Uuid, currency: &str, from: NaiveDate, to: NaiveDate) -> Result<Vec<Worth>> {
    let rows: Vec<(NaiveDate, String, Decimal, Decimal, Vec<String>)> = sqlx::query_as(
        "SELECT on_date, currency, assets, liabilities, left_out FROM worth_days
          WHERE owner_id = $1 AND currency = $2 AND on_date BETWEEN $3 AND $4
          ORDER BY on_date",
    )
    .bind(owner_id)
    .bind(currency)
    .bind(from)
    .bind(to)
    .fetch_all(pool)
    .await
    .context("reading a history")?;
    Ok(rows
        .into_iter()
        .map(|(on, currency, assets, liabilities, left_out)| Worth {
            on,
            currency,
            assets: assets.normalize(),
            liabilities: liabilities.normalize(),
            net: (assets - liabilities).normalize(),
            left_out,
            stale: false,
        })
        .collect())
}

/// Records that a person looked today; returns the last day before it that
/// they did.
///
/// # Errors
///
/// Returns an error when the write fails.
pub async fn visit(pool: &PgPool, owner_id: Uuid, today: NaiveDate) -> Result<Option<NaiveDate>> {
    sqlx::query("INSERT INTO visits (owner_id, on_date) VALUES ($1, $2) ON CONFLICT DO NOTHING")
        .bind(owner_id)
        .bind(today)
        .execute(pool)
        .await
        .context("recording a visit")?;
    previous_visit(pool, owner_id, today).await
}

/// The last day before `today` a person looked.
///
/// # Errors
///
/// Returns an error when the query fails.
pub async fn previous_visit(pool: &PgPool, owner_id: Uuid, today: NaiveDate) -> Result<Option<NaiveDate>> {
    sqlx::query_scalar("SELECT max(on_date) FROM visits WHERE owner_id = $1 AND on_date < $2")
        .bind(owner_id)
        .bind(today)
        .fetch_one(pool)
        .await
        .context("reading the last visit")
}

/// When a person is next paid, as they said it.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct PaydayPlan {
    /// The day.
    pub on_date: NaiveDate,
    /// What is expected.
    pub amount: Option<Decimal>,
    /// In what.
    pub currency: Option<String>,
}

/// A person's next payday, when they have said.
///
/// # Errors
///
/// Returns an error when the query fails.
pub async fn payday(pool: &PgPool, owner_id: Uuid) -> Result<Option<PaydayPlan>> {
    sqlx::query_as("SELECT on_date, amount, currency FROM paydays WHERE owner_id = $1")
        .bind(owner_id)
        .fetch_optional(pool)
        .await
        .context("reading a payday")
}

/// Says when a person is next paid.
///
/// # Errors
///
/// Returns an error when the write fails.
pub async fn set_payday(pool: &PgPool, owner_id: Uuid, plan: &PaydayPlan) -> Result<()> {
    sqlx::query(
        "INSERT INTO paydays (owner_id, on_date, amount, currency) VALUES ($1, $2, $3, $4)
         ON CONFLICT (owner_id) DO UPDATE SET on_date = EXCLUDED.on_date, amount = EXCLUDED.amount,
                                              currency = EXCLUDED.currency, updated_at = now()",
    )
    .bind(owner_id)
    .bind(plan.on_date)
    .bind(plan.amount)
    .bind(plan.currency.as_deref())
    .execute(pool)
    .await
    .context("setting a payday")?;
    Ok(())
}

/// Forgets a person's payday and the bills before it; `true` when there was
/// one.
///
/// # Errors
///
/// Returns an error when the write fails.
pub async fn forget_payday(pool: &PgPool, owner_id: Uuid) -> Result<bool> {
    let mut transaction = pool.begin().await.context("opening a transaction")?;
    sqlx::query("DELETE FROM bills WHERE owner_id = $1")
        .bind(owner_id)
        .execute(&mut *transaction)
        .await
        .context("forgetting bills")?;
    let deleted = sqlx::query("DELETE FROM paydays WHERE owner_id = $1")
        .bind(owner_id)
        .execute(&mut *transaction)
        .await
        .context("forgetting a payday")?;
    transaction.commit().await.context("forgetting a payday")?;
    Ok(deleted.rows_affected() > 0)
}

/// A person's bills, by the day each is due.
///
/// # Errors
///
/// Returns an error when the query fails.
pub async fn bills(pool: &PgPool, owner_id: Uuid) -> Result<Vec<Bill>> {
    let bills: Vec<Bill> = sqlx::query_as("SELECT id, name, amount, currency, due_on FROM bills WHERE owner_id = $1 ORDER BY due_on, lower(name), id")
        .bind(owner_id)
        .fetch_all(pool)
        .await
        .context("listing bills")?;
    Ok(bills.into_iter().map(said).collect())
}

/// A bill's amount as it was said: the column keeps eighteen places, and
/// `10.000000000000000000` is not what anyone typed.
fn said(bill: Bill) -> Bill {
    Bill {
        amount: bill.amount.normalize(),
        ..bill
    }
}

/// Records a bill.
///
/// # Errors
///
/// Returns an error when the write fails.
pub async fn add_bill(pool: &PgPool, owner_id: Uuid, name: &str, amount: Decimal, currency: &str, due_on: NaiveDate) -> Result<Bill> {
    sqlx::query_as(
        "INSERT INTO bills (owner_id, name, amount, currency, due_on) VALUES ($1, $2, $3, $4, $5)
         RETURNING id, name, amount, currency, due_on",
    )
    .bind(owner_id)
    .bind(name)
    .bind(amount)
    .bind(currency)
    .bind(due_on)
    .fetch_one(pool)
    .await
    .context("recording a bill")
    .map(said)
}

/// Forgets a bill; `false` when the person had no such bill.
///
/// # Errors
///
/// Returns an error when the write fails.
pub async fn remove_bill(pool: &PgPool, owner_id: Uuid, id: Uuid) -> Result<bool> {
    let deleted = sqlx::query("DELETE FROM bills WHERE owner_id = $1 AND id = $2")
        .bind(owner_id)
        .bind(id)
        .execute(pool)
        .await
        .context("forgetting a bill")?;
    Ok(deleted.rows_affected() > 0)
}
