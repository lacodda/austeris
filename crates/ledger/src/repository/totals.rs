//! What money was spent on and earned from, gathered by category, tag,
//! counterparty, place or country.
//!
//! One query shape for all five. Each sums the lines on categories - what the
//! money was for - and only the grouping changes, so "what did the holiday go
//! on" is the category grouping filtered to a tag, and "who got how much" the
//! counterparty grouping, with the same rules for what counts.

use anyhow::{Context, Result};
use chrono::{Datelike, Months, NaiveDate};
use rust_decimal::Decimal;
use sqlx::PgPool;
use uuid::Uuid;

use super::RateBook;
use crate::model::{Converted, Flowed, Group, GroupBy, Month};

/// A group's sums in one currency on one day, as they come back: the group,
/// its name, the currency, the day, spent and earned. By day, so each day's
/// money can be converted at that day's rate.
type TotalsRow = (Option<Uuid>, Option<String>, String, NaiveDate, Decimal, Decimal);

/// How many places a converted amount carries - the scale balances are
/// converted to, for the same reason (`balance::SCALE`).
const SCALE: u32 = 18;

/// Which lines to sum.
#[derive(Debug, Clone, Default)]
pub struct TotalsFilter {
    /// Only entries on or after this day.
    pub from: Option<NaiveDate>,
    /// Only entries on or before this day.
    pub to: Option<NaiveDate>,
    /// Only entries carrying this tag, by name in any case.
    pub tag: Option<String>,
    /// Only entries with this counterparty.
    pub counterparty_id: Option<Uuid>,
    /// Only entries moving this account.
    pub account_id: Option<Uuid>,
}

/// The part every grouping shares: which lines, and what is summed of them.
///
/// Held entries count: the money was spent the day it was spent, whenever the
/// bank gets round to posting it. A day is the day it happened, not the day it
/// posted, for the same reason.
///
/// A draft's money counts too, by the way it went: money that arrived on the
/// unsorted side was spent, money that left it was earned. It is grouped
/// under no category - the group of what is not sorted yet - so the groups
/// still account for every line, and a month of drafts is not a month in
/// which nothing was spent.
macro_rules! totals {
    ($group:literal, $join:literal) => {
        concat!(
            "SELECT ",
            $group,
            ", l.currency, e.occurred_on,
                    COALESCE(SUM(l.amount) FILTER (WHERE c.flow = 'expense' OR (l.side = 'unsorted' AND l.amount > 0)), 0) AS spent,
                    COALESCE(-SUM(l.amount) FILTER (WHERE c.flow = 'income' OR (l.side = 'unsorted' AND l.amount < 0)), 0) AS earned
               FROM entry_lines l
               JOIN entries e ON e.id = l.entry_id
               LEFT JOIN categories c ON c.id = l.category_id ",
            $join,
            " WHERE e.owner_id = $1 AND l.side IN ('category', 'unsorted')
                AND ($2::date IS NULL OR e.occurred_on >= $2)
                AND ($3::date IS NULL OR e.occurred_on <= $3)
                AND ($4::text IS NULL OR EXISTS (SELECT 1 FROM entry_tags ft JOIN tags tt ON tt.id = ft.tag_id
                                                  WHERE ft.entry_id = e.id AND lower(tt.name) = lower($4)))
                AND ($5::uuid IS NULL OR e.counterparty_id = $5)
                AND ($6::uuid IS NULL OR EXISTS (SELECT 1 FROM entry_lines fa WHERE fa.entry_id = e.id AND fa.account_id = $6))
              GROUP BY 1, 2, l.currency, e.occurred_on
              ORDER BY 2 NULLS LAST, 1, l.currency, e.occurred_on"
        )
    };
}

/// The lines on categories, summed per group and currency - and in `into`
/// as well, when it is given, each day's money at that day's rate.
///
/// # Errors
///
/// Returns an error when the query fails.
pub async fn totals(pool: &PgPool, owner_id: Uuid, by: GroupBy, filter: &TotalsFilter, into: Option<&str>) -> Result<Vec<Group>> {
    let query = match by {
        GroupBy::Category => totals!("c.id, c.name", ""),
        GroupBy::Tag => totals!(
            "t.id, t.name",
            "LEFT JOIN entry_tags et ON et.entry_id = e.id LEFT JOIN tags t ON t.id = et.tag_id"
        ),
        GroupBy::Counterparty => totals!("cp.id, cp.name", "LEFT JOIN counterparties cp ON cp.id = e.counterparty_id"),
        GroupBy::Place => totals!(
            "p.id, CASE WHEN p.city IS NULL THEN p.country::text ELSE p.city || ', ' || p.country END",
            "LEFT JOIN places p ON p.id = e.place_id"
        ),
        GroupBy::Country => totals!("NULL::uuid, p.country::text", "LEFT JOIN places p ON p.id = e.place_id"),
    };
    let rows = rows(pool, query, owner_id, filter).await?;
    let book = book(pool, &rows, into).await?;
    Ok(gather(rows, into.zip(book.as_ref())))
}

/// What was spent and earned in each month from the one `from` falls in to
/// the one `to` falls in, every month of them listed - and in `into` as well,
/// when it is given, each day's money at that day's rate.
///
/// `to` is the last day counted, so a month still under way is counted up to
/// it.
///
/// # Errors
///
/// Returns an error when the query fails.
pub async fn cashflow(pool: &PgPool, owner_id: Uuid, from: NaiveDate, to: NaiveDate, filter: &TotalsFilter, into: Option<&str>) -> Result<Vec<Month>> {
    let first = from.with_day(1).unwrap_or(from);
    let filter = TotalsFilter {
        from: Some(first),
        to: Some(to),
        ..filter.clone()
    };
    let rows = rows(pool, totals!("NULL::uuid, to_char(e.occurred_on, 'YYYY-MM')", ""), owner_id, &filter).await?;
    let book = book(pool, &rows, into).await?;
    let mut gathered: Vec<Group> = gather(rows, into.zip(book.as_ref()));

    let mut months = Vec::new();
    let mut month = first;
    while month <= to {
        let name = format!("{:04}-{:02}", month.year(), month.month());
        let found = gathered
            .iter()
            .position(|group| group.name.as_deref() == Some(name.as_str()))
            .map(|at| gathered.swap_remove(at));
        months.push(match found {
            Some(group) => Month {
                month: name,
                amounts: group.amounts,
                converted: group.converted,
            },
            None => Month {
                month: name,
                amounts: Vec::new(),
                converted: into.map(nothing_in),
            },
        });
        let Some(next) = month.checked_add_months(Months::new(1)) else { break };
        month = next;
    }
    Ok(months)
}

/// Nothing spent or earned, in a currency.
fn nothing_in(currency: &str) -> Converted {
    Converted {
        currency: currency.to_owned(),
        spent: Decimal::ZERO,
        earned: Decimal::ZERO,
        unconverted: Vec::new(),
        stale: Vec::new(),
    }
}

async fn rows(pool: &PgPool, query: &'static str, owner_id: Uuid, filter: &TotalsFilter) -> Result<Vec<TotalsRow>> {
    sqlx::query_as(query)
        .bind(owner_id)
        .bind(filter.from)
        .bind(filter.to)
        .bind(filter.tag.as_deref())
        .bind(filter.counterparty_id)
        .bind(filter.account_id)
        .fetch_all(pool)
        .await
        .context("adding up what money went on")
}

/// The rates the rows' days need, when a currency was asked for.
async fn book(pool: &PgPool, rows: &[TotalsRow], into: Option<&str>) -> Result<Option<RateBook>> {
    let Some(into) = into else { return Ok(None) };
    let (Some(from), Some(to)) = (rows.iter().map(|row| row.3).min(), rows.iter().map(|row| row.3).max()) else {
        return Ok(Some(RateBook::default()));
    };
    let mut currencies: Vec<String> = rows.iter().map(|row| row.2.clone()).collect();
    currencies.sort_unstable();
    currencies.dedup();
    Ok(Some(RateBook::load(pool, &currencies, into, from, to).await?))
}

/// The rows folded into groups: per currency, and converted when a book of
/// rates is given.
fn gather(rows: Vec<TotalsRow>, into: Option<(&str, &RateBook)>) -> Vec<Group> {
    // The rows come ordered by group, so each group's currencies and days are
    // consecutive.
    let mut groups: Vec<Group> = Vec::new();
    for (id, name, currency, day, spent, earned) in rows {
        let same = groups.last().is_some_and(|last| last.id == id && last.name == name);
        if !same {
            groups.push(Group {
                id,
                name,
                amounts: Vec::new(),
                converted: into.map(|(target, _)| nothing_in(target)),
            });
        }
        let Some(group) = groups.last_mut() else { continue };
        match group.amounts.iter_mut().find(|flowed| flowed.currency == currency) {
            Some(flowed) => {
                flowed.spent += spent;
                flowed.earned += earned;
            }
            None => group.amounts.push(Flowed {
                currency: currency.clone(),
                spent,
                earned,
            }),
        }
        if let (Some((target, book)), Some(converted)) = (into, group.converted.as_mut()) {
            match book.rate(&currency, target, day) {
                Some(rate) => {
                    converted.spent = (converted.spent + (spent * rate.rate).round_dp(SCALE)).round_dp(SCALE);
                    converted.earned = (converted.earned + (earned * rate.rate).round_dp(SCALE)).round_dp(SCALE);
                    if rate.stale && !converted.stale.contains(&currency) {
                        converted.stale.push(currency.clone());
                    }
                }
                None => {
                    if !converted.unconverted.contains(&currency) {
                        converted.unconverted.push(currency.clone());
                    }
                }
            }
        }
    }
    groups
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use chrono::NaiveDate;
    use rust_decimal::Decimal;

    use super::{RateBook, gather};

    fn decimal(digits: &str) -> Decimal {
        Decimal::from_str(digits).expect("a decimal")
    }

    #[test]
    fn a_group_in_two_currencies_and_on_two_days_is_one_group_with_two_amounts() {
        let day = |d| NaiveDate::from_ymd_opt(2026, 11, d).expect("a date");
        let rows = vec![
            (None, Some("Food".to_owned()), "PYG".to_owned(), day(1), decimal("10000"), decimal("0")),
            (None, Some("Food".to_owned()), "PYG".to_owned(), day(2), decimal("5000"), decimal("0")),
            (None, Some("Food".to_owned()), "USD".to_owned(), day(2), decimal("3"), decimal("0")),
            (None, Some("Rent".to_owned()), "USD".to_owned(), day(1), decimal("400"), decimal("0")),
        ];
        let groups = gather(rows, None);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].amounts.len(), 2);
        assert_eq!(groups[0].amounts[0].spent, decimal("15000"));
        assert!(groups[0].converted.is_none());
    }

    #[test]
    fn money_with_no_rate_on_its_day_is_named_rather_than_counted_as_nothing() {
        let day = NaiveDate::from_ymd_opt(2026, 11, 1).expect("a date");
        let rows = vec![
            (None, Some("Food".to_owned()), "PYG".to_owned(), day, decimal("10000"), decimal("0")),
            (None, Some("Food".to_owned()), "USD".to_owned(), day, decimal("3"), decimal("0")),
        ];
        let groups = gather(rows, Some(("USD", &RateBook::default())));
        let converted = groups[0].converted.as_ref().expect("converted");
        assert_eq!(converted.spent, decimal("3"));
        assert_eq!(converted.unconverted, ["PYG"]);
    }
}
