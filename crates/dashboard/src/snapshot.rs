//! Keeping what each person had at the end of every day.
//!
//! Once an hour, and whenever someone arrives or changes their currency, each
//! person's history is brought up to date: today is taken again, so are the
//! days of the week before it - an expense recorded on Monday for Saturday
//! changes Saturday - and any day not yet worked out back to the start of
//! their books, at most a year ago, is worked out once. A person arriving
//! late has their year all the same.

use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use chrono::{Days, NaiveDate, Utc};
use sqlx::PgPool;
use tokio::sync::Notify;

use crate::peers::{Ledger, Portfolio};
use crate::repository::{self, Person};
use crate::worth;

/// How far back a history reaches: a year, and the day a year ago, so a year
/// ago today can be compared with.
pub const HISTORY_DAYS: u64 = 366;

/// How many days before today are taken again on every round: late entries
/// still change them.
pub const RETAKEN_DAYS: u64 = 7;

/// How often every history is brought up to date on its own.
pub const EVERY: Duration = Duration::from_hours(1);

/// What a round did for one person.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Taken {
    /// Days worked out and kept.
    pub days: usize,
}

/// Brings one person's history up to date.
///
/// # Errors
///
/// Returns an error when the ledger does not answer or this schema cannot be
/// written. A portfolio that does not answer leaves its positions out of the
/// days, by name.
pub async fn take<L: Ledger, P: Portfolio>(pool: &PgPool, ledger: &L, portfolio: &P, person: &Person, today: NaiveDate) -> Result<Taken> {
    let accounts = ledger.accounts(person.owner_id).await?;
    let now = worth::of_day(ledger, portfolio, &accounts, person.owner_id, today, true, &person.currency).await?;
    let earliest = today - Days::new(HISTORY_DAYS);
    let Some(since) = now.since else {
        // No books: nothing to remember.
        repository::forget_before(pool, person.owner_id, &person.currency, today + Days::new(1)).await?;
        return Ok(Taken::default());
    };
    let start = since.max(earliest).min(today);
    repository::forget_before(pool, person.owner_id, &person.currency, start).await?;
    repository::keep_day(pool, person.owner_id, &now.worth).await?;

    let known = repository::worked_out(pool, person.owner_id, &person.currency, start).await?;
    let retake_from = today - Days::new(RETAKEN_DAYS);
    let mut taken = Taken { days: 1 };
    let mut day = start;
    while day < today {
        if day >= retake_from || known.binary_search(&day).is_err() {
            let worked = worth::of_day(ledger, portfolio, &accounts, person.owner_id, day, false, &person.currency).await?;
            repository::keep_day(pool, person.owner_id, &worked.worth).await?;
            taken.days += 1;
        }
        day = day + Days::new(1);
    }
    Ok(taken)
}

/// Brings every history up to date once an hour, and at once when `wake` is
/// told someone arrived or chose another currency - forever.
pub async fn every_hour<L: Ledger, P: Portfolio>(pool: PgPool, ledger: L, portfolio: P, wake: Arc<Notify>) {
    // Long enough for a process running every service to have its listeners
    // up, so the first round is not a failure by timing.
    tokio::time::sleep(Duration::from_secs(15)).await;
    loop {
        round(&pool, &ledger, &portfolio).await;
        tokio::select! {
            () = tokio::time::sleep(EVERY) => {}
            () = wake.notified() => {}
        }
    }
}

/// One round over everyone. One person's failure costs their history this
/// round and nobody else's.
async fn round<L: Ledger, P: Portfolio>(pool: &PgPool, ledger: &L, portfolio: &P) {
    let people = match repository::people(pool).await {
        Ok(people) => people,
        Err(error) => {
            tracing::error!(error = format!("{error:#}"), "listing the people to keep histories for failed");
            return;
        }
    };
    let today = Utc::now().date_naive();
    for person in &people {
        match take(pool, ledger, portfolio, person, today).await {
            Ok(taken) => tracing::debug!(owner = %person.owner_id, days = taken.days, "history brought up to date"),
            Err(error) => tracing::warn!(owner = %person.owner_id, error = format!("{error:#}"), "bringing a history up to date failed"),
        }
    }
}
