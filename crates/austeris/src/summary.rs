//! The `summary` subcommand: a month of money as a Markdown note.
//!
//! `austeris summary` prints last month - what the person was worth at its
//! end and how far that moved, what came in and went out, where it went, and
//! what each account held - and `--md` writes it as `YYYY-MM.md` into a folder
//! of notes, a vault's, by explicit command and never on its own.
//!
//! Like every command here it is a client of the gateway under the person's
//! session (ADR 0001): the figures are the ones the screens show, worked out
//! by the services, never a second reading of the books in the terminal.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use anyhow::{Context, Result, bail};
use chrono::{Datelike, Days, Months, NaiveDate};
use rust_decimal::Decimal;
use serde::Deserialize;

use crate::add::{answered, base_url, read_session};

/// Arguments to `austeris summary`.
#[derive(Debug, clap::Args)]
pub struct SummaryArgs {
    /// The month, as `YYYY-MM`. The last month that has ended when omitted.
    #[arg(long, value_name = "YYYY-MM")]
    pub month: Option<String>,

    /// Write it as `YYYY-MM.md` into a folder of notes rather than print it.
    #[arg(long)]
    pub md: bool,

    /// The folder `--md` writes into; `AUSTERIS_SUMMARY_DIR` when omitted.
    #[arg(long, value_name = "DIR", requires = "md")]
    pub to: Option<PathBuf>,
}

/// The variable naming the folder `--md` writes into.
const SUMMARY_DIR: &str = "AUSTERIS_SUMMARY_DIR";

/// How many categories are named before the rest are added up as one.
const NAMED: usize = 8;

/// Prints a month's summary, or writes it as a note.
///
/// # Errors
///
/// Returns an error when there is no session, the month is not one, the
/// installation does not answer, or the note cannot be written.
pub async fn summary(args: &SummaryArgs) -> Result<()> {
    let today = chrono::Local::now().date_naive();
    let first = match &args.month {
        Some(month) => NaiveDate::from_str(&format!("{month}-01")).with_context(|| format!("`{month}` is not a month (YYYY-MM)"))?,
        None => last_month(today),
    };
    if first > today {
        bail!("{} has not begun", first.format("%Y-%m"));
    }
    let folder = if args.md { Some(folder(args.to.as_deref())?) } else { None };

    let month = fetch(&read_session()?, first, today).await?;
    let note = render(&month);
    match folder {
        Some(folder) => {
            std::fs::create_dir_all(&folder).with_context(|| format!("creating {}", folder.display()))?;
            let path = folder.join(format!("{}.md", first.format("%Y-%m")));
            std::fs::write(&path, note).with_context(|| format!("writing {}", path.display()))?;
            println!("Wrote {}", path.display());
        }
        None => print!("{note}"),
    }
    Ok(())
}

/// The first day of the month before the one `today` is in.
fn last_month(today: NaiveDate) -> NaiveDate {
    let this = today.with_day(1).unwrap_or(today);
    this.checked_sub_months(Months::new(1)).unwrap_or(this)
}

/// Where `--md` writes: the folder given, else the one the variable names.
fn folder(given: Option<&Path>) -> Result<PathBuf> {
    if let Some(given) = given {
        return Ok(given.to_owned());
    }
    match std::env::var_os(SUMMARY_DIR) {
        Some(dir) if !dir.is_empty() => Ok(PathBuf::from(dir)),
        _ => bail!("say where the note goes: --to DIR, or {SUMMARY_DIR}"),
    }
}

/// Everything a month's note is written from.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Month {
    first: NaiveDate,
    last: NaiveDate,
    /// Whether the month is still under way: counted up to today.
    running: bool,
    currency: String,
    /// What the person was worth at the end of the month, and at the end of
    /// the one before, when those days are kept.
    worth: Option<Decimal>,
    worth_before: Option<Decimal>,
    earned: Decimal,
    spent: Decimal,
    /// Spending by top-level category, biggest first.
    categories: Vec<(String, Decimal)>,
    accounts: Vec<Held>,
    /// Currencies some money was in that had no rate, and is not counted.
    unconverted: Vec<String>,
}

/// An account at the end of the month.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Held {
    name: String,
    currency: String,
    amount: Decimal,
    converted: Option<Decimal>,
}

#[derive(Debug, Deserialize)]
struct Reading {
    currency: String,
}

#[derive(Debug, Deserialize)]
struct History {
    currency: String,
    days: Vec<Day>,
}

#[derive(Debug, Deserialize)]
struct Day {
    on: NaiveDate,
    net: Decimal,
}

#[derive(Debug, Deserialize)]
struct Cashflow {
    months: Vec<CashflowMonth>,
}

#[derive(Debug, Deserialize)]
struct CashflowMonth {
    converted: Option<Converted>,
}

#[derive(Debug, Deserialize)]
struct Converted {
    spent: Decimal,
    earned: Decimal,
    #[serde(default)]
    unconverted: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct Totals {
    groups: Vec<Group>,
}

#[derive(Debug, Deserialize)]
struct Group {
    id: Option<String>,
    name: Option<String>,
    converted: Option<Converted>,
}

#[derive(Debug, Deserialize)]
struct Category {
    id: String,
    parent_id: Option<String>,
    name: String,
}

#[derive(Debug, Deserialize)]
struct Balances {
    accounts: Vec<Balance>,
}

#[derive(Debug, Deserialize)]
struct Balance {
    name: String,
    currency: String,
    amount: Decimal,
    converted: Option<Decimal>,
}

/// One answer of the gateway's, read as `T`.
async fn get<T: serde::de::DeserializeOwned>(session: &str, path: &str, query: &[(&str, String)]) -> Result<T> {
    let response = austeris_common::http::client()
        .get(format!("{}/api/v1/{path}", base_url()))
        .query(query)
        .header(reqwest::header::COOKIE, session)
        .send()
        .await
        .with_context(|| format!("reaching austeris at {}", base_url()))?;
    answered(response).await?.json().await.with_context(|| format!("reading {path}"))
}

/// Asks the installation for everything the month's note says.
async fn fetch(session: &str, first: NaiveDate, today: NaiveDate) -> Result<Month> {
    let end = first.checked_add_months(Months::new(1)).map_or(first, |next| next - Days::new(1));
    let running = end >= today;
    let last = end.min(today);
    let before = first - Days::new(1);

    let reading: Reading = get(session, "dashboard/currency", &[]).await?;
    let currency = reading.currency;
    let history: History = get(session, "dashboard/worth", &[("from", before.to_string()), ("to", last.to_string())]).await?;
    let net_on = |day: NaiveDate| {
        (history.currency == currency)
            .then(|| history.days.iter().find(|kept| kept.on == day).map(|kept| kept.net))
            .flatten()
    };
    let window = [("from", first.to_string()), ("to", last.to_string()), ("currency", currency.clone())];
    let cashflow: Cashflow = get(session, "ledger/cashflow", &window).await?;
    let mut by = vec![("by", "category".to_owned())];
    by.extend(window.iter().cloned());
    let totals: Totals = get(session, "ledger/totals", &by).await?;
    let categories: Vec<Category> = get(session, "ledger/categories", &[]).await?;
    let balances: Balances = get(session, "ledger/balances", &[("as_of", last.to_string()), ("currency", currency.clone())]).await?;

    let (worth, worth_before) = (net_on(last), net_on(before));
    let converted = cashflow.months.into_iter().filter_map(|month| month.converted).collect::<Vec<_>>();
    let mut unconverted: Vec<String> = converted.iter().flat_map(|month| month.unconverted.iter().cloned()).collect();
    unconverted.sort();
    unconverted.dedup();
    Ok(Month {
        first,
        last,
        running,
        currency,
        worth,
        worth_before,
        earned: converted.iter().map(|month| month.earned).sum(),
        spent: converted.iter().map(|month| month.spent).sum(),
        categories: by_root(&totals.groups, &categories),
        accounts: balances
            .accounts
            .into_iter()
            .filter(|held| !held.amount.is_zero())
            .map(|held| Held {
                name: held.name,
                currency: held.currency,
                amount: held.amount,
                converted: held.converted,
            })
            .collect(),
        unconverted,
    })
}

/// Spending by top-level category: a child's money under the root it sits in,
/// biggest first; the money on no category yet under its own name.
fn by_root(groups: &[Group], categories: &[Category]) -> Vec<(String, Decimal)> {
    let by_id: HashMap<&str, &Category> = categories.iter().map(|category| (category.id.as_str(), category)).collect();
    let root = |id: &str| {
        let mut at = by_id.get(id).copied();
        for _ in 0..=by_id.len() {
            match at
                .and_then(|category| category.parent_id.as_deref())
                .and_then(|parent| by_id.get(parent).copied())
            {
                Some(parent) => at = Some(parent),
                None => break,
            }
        }
        at
    };
    let mut spent: Vec<(String, Decimal)> = Vec::new();
    for group in groups {
        let amount = group.converted.as_ref().map_or(Decimal::ZERO, |converted| converted.spent);
        if amount <= Decimal::ZERO {
            continue;
        }
        let name = group
            .id
            .as_deref()
            .and_then(root)
            .map(|category| category.name.clone())
            .or_else(|| group.name.clone())
            .unwrap_or_else(|| "Not sorted yet".to_owned());
        match spent.iter_mut().find(|(known, _)| *known == name) {
            Some((_, sum)) => *sum += amount,
            None => spent.push((name, amount)),
        }
    }
    spent.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    spent
}

/// An amount as a note writes it: the currency's own places, groups of three.
fn amount(value: Decimal, currency: &str) -> String {
    let rounded = austeris_ledger::currency::round(value, currency);
    let places = austeris_ledger::currency::minor_units(currency).unwrap_or_else(|| rounded.normalize().scale());
    let text = format!("{:.*}", usize::try_from(places).unwrap_or(2), rounded.abs());
    let (whole, fraction) = text.split_once('.').map_or((text.as_str(), None), |(whole, fraction)| (whole, Some(fraction)));
    let mut grouped = String::new();
    for (index, digit) in whole.chars().enumerate() {
        if index > 0 && (whole.len() - index) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    let sign = if rounded.is_sign_negative() && !rounded.is_zero() { "-" } else { "" };
    match fraction {
        Some(fraction) => format!("{sign}{grouped}.{fraction}"),
        None => format!("{sign}{grouped}"),
    }
}

/// An amount with its sign always written.
fn signed(value: Decimal, currency: &str) -> String {
    if value > Decimal::ZERO {
        format!("+{}", amount(value, currency))
    } else {
        amount(value, currency)
    }
}

/// The note.
fn render(month: &Month) -> String {
    let currency = &month.currency;
    // Line by line, and joined once: each line is a sentence of the note.
    let mut lines: Vec<String> = vec![
        "---".to_owned(),
        format!("month: {}", month.first.format("%Y-%m")),
        format!("currency: {currency}"),
    ];
    if let Some(worth) = month.worth {
        lines.push(format!("net_worth: {}", worth.round_dp(2).normalize()));
    }
    lines.push(format!("earned: {}", month.earned.round_dp(2).normalize()));
    lines.push(format!("spent: {}", month.spent.round_dp(2).normalize()));
    lines.push("---".to_owned());
    lines.push(String::new());
    lines.push(format!("# {}", month.first.format("%B %Y")));
    lines.push(String::new());
    if month.running {
        lines.push(format!("_So far: up to {}._", month.last));
        lines.push(String::new());
    }

    lines.push(match (month.worth, month.worth_before) {
        (Some(worth), Some(before)) => format!(
            "Net worth **{} {currency}** at {} - {} since the month before.",
            amount(worth, currency),
            if month.running { "the latest" } else { "the end of the month" },
            signed(worth - before, currency),
        ),
        (Some(worth), None) => format!("Net worth **{} {currency}**.", amount(worth, currency)),
        _ => "Net worth: not worked out for these days yet - open the dashboard once, and run this again.".to_owned(),
    });
    lines.push(String::new());

    lines.push(format!("| | {currency} |"));
    lines.push("| --- | ---: |".to_owned());
    lines.push(format!("| Earned | {} |", amount(month.earned, currency)));
    lines.push(format!("| Spent | {} |", amount(month.spent, currency)));
    lines.push(format!("| Left | {} |", signed(month.earned - month.spent, currency)));
    lines.push(String::new());

    if !month.categories.is_empty() {
        lines.push("## Where it went".to_owned());
        lines.push(String::new());
        lines.push("| Category | Spent | Share |".to_owned());
        lines.push("| --- | ---: | ---: |".to_owned());
        let total: Decimal = month.categories.iter().map(|(_, spent)| *spent).sum();
        let rest: Decimal = month.categories.iter().skip(NAMED).map(|(_, spent)| *spent).sum();
        let share = |part: Decimal| {
            if total.is_zero() {
                "-".to_owned()
            } else {
                format!("{}%", (part * Decimal::ONE_HUNDRED / total).round())
            }
        };
        for (name, spent) in month.categories.iter().take(NAMED) {
            lines.push(format!("| {} | {} | {} |", name.replace('|', "\\|"), amount(*spent, currency), share(*spent)));
        }
        if !rest.is_zero() {
            lines.push(format!("| Everything else | {} | {} |", amount(rest, currency), share(rest)));
        }
        lines.push(String::new());
    }

    if !month.accounts.is_empty() {
        lines.push(format!("## Accounts on {}", month.last));
        lines.push(String::new());
        lines.push(format!("| Account | Balance | In {currency} |"));
        lines.push("| --- | ---: | ---: |".to_owned());
        for held in &month.accounts {
            lines.push(format!(
                "| {} | {} {} | {} |",
                held.name.replace('|', "\\|"),
                amount(held.amount, &held.currency),
                held.currency,
                held.converted.map_or_else(|| "no rate".to_owned(), |converted| amount(converted, currency)),
            ));
        }
        lines.push(String::new());
    }

    if !month.unconverted.is_empty() {
        lines.push(format!("_Not counted - no rate known for {}._", month.unconverted.join(", ")));
    }
    let mut note = lines.join("\n");
    note.push('\n');
    note
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use chrono::NaiveDate;
    use rust_decimal::Decimal;

    use super::{Category, Converted, Group, Held, Month, amount, by_root, last_month, render};

    fn decimal(digits: &str) -> Decimal {
        Decimal::from_str(digits).expect("a decimal")
    }

    fn day(text: &str) -> NaiveDate {
        NaiveDate::from_str(text).expect("a day")
    }

    #[test]
    fn amounts_are_written_in_their_currencys_places_with_groups_of_three() {
        assert_eq!(amount(decimal("1234567.891"), "USD"), "1,234,567.89");
        assert_eq!(amount(decimal("-45000.4"), "PYG"), "-45,000");
        assert_eq!(amount(decimal("0.015000000000000000"), "BTC"), "0.015");
        assert_eq!(amount(decimal("999"), "USD"), "999.00");
    }

    #[test]
    fn last_month_is_the_one_before_this_across_a_year() {
        assert_eq!(last_month(day("2026-01-14")), day("2025-12-01"));
        assert_eq!(last_month(day("2026-12-01")), day("2026-11-01"));
    }

    #[test]
    fn spending_is_gathered_under_the_root_categories() {
        let categories = vec![
            Category {
                id: "food".to_owned(),
                parent_id: None,
                name: "Food".to_owned(),
            },
            Category {
                id: "cafe".to_owned(),
                parent_id: Some("food".to_owned()),
                name: "Cafe".to_owned(),
            },
        ];
        let spent = |amount: &str| {
            Some(Converted {
                spent: decimal(amount),
                earned: Decimal::ZERO,
                unconverted: Vec::new(),
            })
        };
        let groups = vec![
            Group {
                id: Some("cafe".to_owned()),
                name: Some("Cafe".to_owned()),
                converted: spent("30"),
            },
            Group {
                id: Some("food".to_owned()),
                name: Some("Food".to_owned()),
                converted: spent("20"),
            },
            Group {
                id: None,
                name: None,
                converted: spent("70"),
            },
        ];
        assert_eq!(
            by_root(&groups, &categories),
            [("Not sorted yet".to_owned(), decimal("70")), ("Food".to_owned(), decimal("50"))]
        );
    }

    #[test]
    fn a_note_says_the_month_its_worth_and_where_the_money_went() {
        let note = render(&Month {
            first: day("2026-11-01"),
            last: day("2026-11-30"),
            running: false,
            currency: "USD".to_owned(),
            worth: Some(decimal("14050.4")),
            worth_before: Some(decimal("13730.3")),
            earned: decimal("1500"),
            spent: decimal("1179.9"),
            categories: vec![("Rent".to_owned(), decimal("800")), ("Food".to_owned(), decimal("379.9"))],
            accounts: vec![Held {
                name: "Wallet".to_owned(),
                currency: "PYG".to_owned(),
                amount: decimal("590000"),
                converted: Some(decimal("100")),
            }],
            unconverted: vec!["BTC".to_owned()],
        });
        assert!(note.starts_with("---\nmonth: 2026-11\ncurrency: USD\nnet_worth: 14050.4\n"), "{note}");
        assert!(note.contains("# November 2026"), "{note}");
        assert!(
            note.contains("Net worth **14,050.40 USD** at the end of the month - +320.10 since the month before."),
            "{note}"
        );
        assert!(note.contains("| Left | +320.10 |"), "{note}");
        assert!(note.contains("| Rent | 800.00 | 68% |"), "{note}");
        assert!(note.contains("| Wallet | 590,000 PYG | 100.00 |"), "{note}");
        assert!(note.contains("_Not counted - no rate known for BTC._"), "{note}");
    }
}
