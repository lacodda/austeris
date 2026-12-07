//! Bringing an account in line with what its bank says, how its balance went
//! day by day, and the days on which nothing was recorded at all.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result};
use austeris_common::Actor;
use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use sqlx::PgPool;
use uuid::Uuid;

use super::{NewLine, Side, books_since, insert_lines, purpose_category};
use crate::model::{AccountDay, EntryStatus, Purpose, Reconciliation};

/// What the entry that posts a difference is called, until the person says
/// more.
pub const RECONCILIATION: &str = "Reconciliation";

/// What reconciling an account came to.
#[derive(Debug)]
pub enum Reconciling {
    /// Recorded, with the difference posted when there was one.
    Done(Reconciliation),
    /// The person has no such account.
    NoAccount,
    /// The account is closed, by its name: nothing is posted to it.
    Closed(String),
    /// The books disagree, and the category the difference is filed under
    /// cannot be had - the person has one by its name that is money coming in.
    NoCategory(anyhow::Error),
}

/// Records what a person read their account held at the end of a day, and
/// posts the difference when the books say otherwise.
///
/// The balance compared is the posted one: lines the bank had posted by the
/// end of the day, held payments not taken off - what a statement shows. The
/// difference goes in on the day itself, as an entry between the account and
/// the ledger's category for money the books missed (`Purpose::Unaccounted`):
/// money that left without a record is money spent, and a report of spending
/// that left it out would be wrong by exactly that much. It is the person's
/// entry like any other, to file elsewhere once they remember what it was.
///
/// The account is locked for the length of it, so two reconciliations of one
/// account take turns and the second reads the books the first corrected.
///
/// # Errors
///
/// Returns an error when the database fails.
pub async fn reconcile(pool: &PgPool, owner_id: Uuid, by: &Actor, account_id: Uuid, on: NaiveDate, balance: Decimal) -> Result<Reconciling> {
    let mut transaction = by.begin(pool).await?;

    let account: Option<(String, String, Option<DateTime<Utc>>)> =
        sqlx::query_as("SELECT name, currency, closed_at FROM accounts WHERE owner_id = $1 AND id = $2 FOR UPDATE")
            .bind(owner_id)
            .bind(account_id)
            .fetch_optional(&mut *transaction)
            .await
            .context("reading the account being reconciled")?;
    let Some((name, currency, closed_at)) = account else {
        return Ok(Reconciling::NoAccount);
    };
    if closed_at.is_some() {
        return Ok(Reconciling::Closed(name));
    }

    let books: Decimal = sqlx::query_scalar(
        "SELECT a.opening_balance + COALESCE((SELECT SUM(l.amount) FROM entry_lines l JOIN entries e ON e.id = l.entry_id
                                               WHERE l.account_id = a.id AND e.cleared_on <= $2), 0)
           FROM accounts a WHERE a.id = $1",
    )
    .bind(account_id)
    .bind(on)
    .fetch_one(&mut *transaction)
    .await
    .context("reading the books' balance on the day")?;
    let difference = (balance - books).normalize();

    let entry_id = if difference.is_zero() {
        None
    } else {
        // Found or made on a connection of its own: a category the person
        // keeps is no part of this reconciliation, and one made for a
        // reconciliation that then fails is still the one the next will use.
        let category = match purpose_category(pool, owner_id, Purpose::Unaccounted).await {
            Ok(category) => category,
            Err(error) if is_from_the_database(&error) => return Err(error),
            Err(error) => return Ok(Reconciling::NoCategory(error)),
        };
        let entry_id: Uuid =
            sqlx::query_scalar("INSERT INTO entries (owner_id, occurred_on, description, status, cleared_on) VALUES ($1, $2, $3, $4, $2) RETURNING id")
                .bind(owner_id)
                .bind(on)
                .bind(RECONCILIATION)
                .bind(EntryStatus::Cleared)
                .fetch_one(&mut *transaction)
                .await
                .context("posting the difference")?;
        let lines = [
            NewLine {
                side: Side::Account(account_id),
                amount: difference,
                currency: currency.clone(),
                note: String::new(),
            },
            NewLine {
                side: Side::Category(category.id),
                amount: -difference,
                currency,
                note: String::new(),
            },
        ];
        insert_lines(&mut transaction, entry_id, &lines).await?;
        Some(entry_id)
    };

    let (id, created_at): (Uuid, DateTime<Utc>) = sqlx::query_as(
        "INSERT INTO reconciliations (owner_id, account_id, on_date, balance, difference, entry_id)
         VALUES ($1, $2, $3, $4, $5, $6) RETURNING id, created_at",
    )
    .bind(owner_id)
    .bind(account_id)
    .bind(on)
    .bind(balance)
    .bind(difference)
    .bind(entry_id)
    .fetch_one(&mut *transaction)
    .await
    .context("recording the reconciliation")?;

    transaction.commit().await.context("reconciling the account")?;

    Ok(Reconciling::Done(Reconciliation {
        id,
        account_id,
        on,
        balance: balance.normalize(),
        difference,
        entry_id,
        off_by: Decimal::ZERO,
        created_at,
    }))
}

/// Whether a failure came from the database rather than from a rule.
fn is_from_the_database(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| cause.downcast_ref::<sqlx::Error>().is_some())
}

/// Every reconciliation of an account, the latest first, each with how far
/// the books have moved since; `None` when the account is not the person's.
///
/// # Errors
///
/// Returns an error when the query fails.
pub async fn reconciliations(pool: &PgPool, owner_id: Uuid, account_id: Uuid) -> Result<Option<Vec<Reconciliation>>> {
    type Row = (Uuid, Uuid, NaiveDate, Decimal, Decimal, Option<Uuid>, Decimal, DateTime<Utc>);

    let theirs: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM accounts WHERE owner_id = $1 AND id = $2)")
        .bind(owner_id)
        .bind(account_id)
        .fetch_one(pool)
        .await
        .context("finding the account")?;
    if !theirs {
        return Ok(None);
    }

    // The entry is named only while it is in the books: one in the trash is
    // not something to open.
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT r.id, r.account_id, r.on_date, r.balance, r.difference, e.id,
                a.opening_balance + COALESCE((SELECT SUM(l.amount) FROM entry_lines l JOIN entries le ON le.id = l.entry_id
                                               WHERE l.account_id = a.id AND le.cleared_on <= r.on_date), 0) - r.balance,
                r.created_at
           FROM reconciliations r
           JOIN accounts a ON a.id = r.account_id
           LEFT JOIN entries e ON e.id = r.entry_id
          WHERE r.owner_id = $1 AND r.account_id = $2
          ORDER BY r.on_date DESC, r.created_at DESC",
    )
    .bind(owner_id)
    .bind(account_id)
    .fetch_all(pool)
    .await
    .context("listing reconciliations")?;

    Ok(Some(
        rows.into_iter()
            .map(|row| Reconciliation {
                id: row.0,
                account_id: row.1,
                on: row.2,
                balance: row.3.normalize(),
                difference: row.4.normalize(),
                entry_id: row.5,
                off_by: row.6.normalize(),
                created_at: row.7,
            })
            .collect(),
    ))
}

/// Takes a reconciliation back, and the entry that posted its difference
/// with it - to the trash, where it can still be restored from. `false` when
/// the person has no such reconciliation.
///
/// Together, in one transaction: a reconciliation typed wrong posted a
/// difference that was never there, and taking back one without the other
/// leaves either a mark on books nobody checked or money nobody lost.
///
/// # Errors
///
/// Returns an error when the delete fails.
pub async fn delete_reconciliation(pool: &PgPool, owner_id: Uuid, by: &Actor, id: Uuid) -> Result<bool> {
    let mut transaction = by.begin(pool).await?;
    let deleted: Option<Option<Uuid>> = sqlx::query_scalar("DELETE FROM reconciliations WHERE owner_id = $1 AND id = $2 RETURNING entry_id")
        .bind(owner_id)
        .bind(id)
        .fetch_optional(&mut *transaction)
        .await
        .context("deleting a reconciliation")?;
    let Some(entry_id) = deleted else {
        return Ok(false);
    };
    if let Some(entry_id) = entry_id {
        sqlx::query("DELETE FROM entries WHERE owner_id = $1 AND id = $2")
            .bind(owner_id)
            .bind(entry_id)
            .execute(&mut *transaction)
            .await
            .context("deleting the difference a reconciliation posted")?;
    }
    transaction.commit().await.context("deleting a reconciliation")?;
    Ok(true)
}

/// An account's balance at the end of each day of a window.
#[derive(Debug, Clone, PartialEq)]
pub struct AccountDays {
    /// The account's currency.
    pub currency: String,
    /// The first day the account's books say anything about: the earlier of
    /// the day it was opened and its first entry's day.
    pub since: NaiveDate,
    /// Every day from `from` - or `since`, when that is later - to `to`.
    pub days: Vec<AccountDay>,
}

/// An account's posted balance at the end of every day from `from` to `to`;
/// `None` when the account is not the person's.
///
/// No day before the account's books begin: a balance of nothing for the
/// months before it was opened is a line nobody drew.
///
/// # Errors
///
/// Returns an error when the query fails.
pub async fn account_days(pool: &PgPool, owner_id: Uuid, account_id: Uuid, from: NaiveDate, to: NaiveDate) -> Result<Option<AccountDays>> {
    let account: Option<(String, Decimal, NaiveDate)> = sqlx::query_as(
        "SELECT a.currency, a.opening_balance,
                LEAST((a.created_at AT TIME ZONE 'UTC')::date,
                      (SELECT min(e.occurred_on) FROM entry_lines l JOIN entries e ON e.id = l.entry_id WHERE l.account_id = a.id))
           FROM accounts a WHERE a.owner_id = $1 AND a.id = $2",
    )
    .bind(owner_id)
    .bind(account_id)
    .fetch_optional(pool)
    .await
    .context("reading the account")?;
    let Some((currency, opening, since)) = account else {
        return Ok(None);
    };

    let start = from.max(since);
    if start > to {
        return Ok(Some(AccountDays {
            currency,
            since,
            days: Vec::new(),
        }));
    }

    let before: Decimal = sqlx::query_scalar(
        "SELECT COALESCE(SUM(l.amount), 0) FROM entry_lines l JOIN entries e ON e.id = l.entry_id
          WHERE l.account_id = $1 AND e.cleared_on < $2",
    )
    .bind(account_id)
    .bind(start)
    .fetch_one(pool)
    .await
    .context("reading the balance before the window")?;
    let moved: BTreeMap<NaiveDate, Decimal> = sqlx::query_as::<_, (NaiveDate, Decimal)>(
        "SELECT e.cleared_on, SUM(l.amount) FROM entry_lines l JOIN entries e ON e.id = l.entry_id
          WHERE l.account_id = $1 AND e.cleared_on BETWEEN $2 AND $3
          GROUP BY e.cleared_on",
    )
    .bind(account_id)
    .bind(start)
    .bind(to)
    .fetch_all(pool)
    .await
    .context("reading what moved the account each day")?
    .into_iter()
    .collect();

    let mut balance = opening + before;
    let days = start
        .iter_days()
        .take_while(|day| *day <= to)
        .map(|on| {
            if let Some(amount) = moved.get(&on) {
                balance += amount;
            }
            AccountDay {
                on,
                balance: balance.normalize(),
            }
        })
        .collect();
    Ok(Some(AccountDays { currency, since, days }))
}

/// The days from `from` to `to` on which the person recorded nothing at all,
/// and the first day looked at - `from`, or the day their books begin when
/// that is later. No days when they have no books yet.
///
/// Any entry counts, whoever posted it: a day with a trade or an imported
/// receipt on it is a day something was written down.
///
/// # Errors
///
/// Returns an error when the query fails.
pub async fn gaps(pool: &PgPool, owner_id: Uuid, from: NaiveDate, to: NaiveDate) -> Result<(NaiveDate, Vec<NaiveDate>)> {
    let Some(since) = books_since(pool, owner_id).await? else {
        return Ok((from, Vec::new()));
    };
    let start = from.max(since);
    if start > to {
        return Ok((start, Vec::new()));
    }
    let recorded: BTreeSet<NaiveDate> =
        sqlx::query_scalar::<_, NaiveDate>("SELECT DISTINCT occurred_on FROM entries WHERE owner_id = $1 AND occurred_on BETWEEN $2 AND $3")
            .bind(owner_id)
            .bind(start)
            .bind(to)
            .fetch_all(pool)
            .await
            .context("reading the days something was recorded")?
            .into_iter()
            .collect();
    let days = start.iter_days().take_while(|day| *day <= to).filter(|day| !recorded.contains(day)).collect();
    Ok((start, days))
}
