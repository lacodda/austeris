//! `austeris reconcile`: the weekly minute from a terminal.
//!
//! What the bank shows is typed in with the account's name, and the ledger
//! compares it with the books on the day: agreeing books are marked, a
//! difference is posted as *Unaccounted*. When there was one, the days of the
//! week before with nothing recorded are named - where it most often is.

use anyhow::{Context, Result};

use crate::add::{Account, answered, base_url, day, named, read_session, trim_zeros};

/// Arguments to `austeris reconcile`.
#[derive(Debug, clap::Args)]
pub struct ReconcileArgs {
    /// The account, by name.
    #[arg(value_name = "ACCOUNT")]
    pub account: String,

    /// What the bank shows the account holds: posted, held payments not
    /// taken off.
    #[arg(value_name = "BALANCE", allow_hyphen_values = true)]
    pub balance: String,

    /// The day the bank showed it, as `YYYY-MM-DD`. Today when omitted.
    #[arg(long, value_name = "DATE")]
    pub on: Option<String>,
}

/// How many days before the reconciled one are looked at for a gap.
const WEEK: i64 = 7;

/// Reconciles an account with what its bank shows.
///
/// # Errors
///
/// Returns an error when there is no session, the balance is not an amount,
/// the account name matches nothing, or the installation refuses.
pub async fn reconcile(args: &ReconcileArgs) -> Result<()> {
    let session = read_session()?;
    // The ledger's own reading of an amount, as for `exchange`.
    let balance = austeris_ledger::parse::amount(&args.balance).with_context(|| format!("`{}` is not an amount", args.balance))?;
    let on = day(args.on.as_deref());

    let client = austeris_common::http::client();
    let response = client
        .get(format!("{}/api/v1/ledger/accounts", base_url()))
        .header(reqwest::header::COOKIE, &session)
        .send()
        .await
        .with_context(|| format!("reaching austeris at {}", base_url()))?;
    let accounts: Vec<Account> = answered(response).await?.json().await.context("reading the accounts")?;
    let account = named(&accounts, &args.account)?;

    let response = client
        .post(format!("{}/api/v1/ledger/accounts/{}/reconciliations", base_url(), account.id))
        .header(reqwest::header::COOKIE, &session)
        .json(&serde_json::json!({ "balance": balance.to_string(), "on": on }))
        .send()
        .await
        .with_context(|| format!("reaching austeris at {}", base_url()))?;
    let done: Reconciliation = answered(response).await?.json().await.context("reading the reconciliation back")?;
    println!("{}", describe(&account.name, &account.currency, &done));

    if is_zero(&done.difference) {
        return Ok(());
    }
    // Where to look for what the difference was. A failure here says nothing
    // about the reconciliation, which is done: it is only not printed.
    let Ok(day) = chrono::NaiveDate::parse_from_str(&done.on, "%Y-%m-%d") else {
        return Ok(());
    };
    let (from, to) = (day - chrono::Duration::days(WEEK), day - chrono::Duration::days(1));
    let gaps = client
        .get(format!("{}/api/v1/ledger/gaps", base_url()))
        .query(&[("from", from.to_string()), ("to", to.to_string())])
        .header(reqwest::header::COOKIE, &session)
        .send()
        .await
        .ok()
        .filter(|response| response.status().is_success());
    if let Some(response) = gaps
        && let Ok(gaps) = response.json::<Gaps>().await
        && let Some(line) = describe_gaps(&gaps.days)
    {
        println!("  {line}");
    }
    Ok(())
}

/// What the installation answers after reconciling.
#[derive(Debug, serde::Deserialize)]
struct Reconciliation {
    on: String,
    difference: String,
}

/// The days nothing was recorded on.
#[derive(Debug, serde::Deserialize)]
struct Gaps {
    days: Vec<String>,
}

/// Whether an amount as the server writes it is zero, in any spelling.
fn is_zero(amount: &str) -> bool {
    amount.trim_start_matches('-').chars().all(|c| c == '0' || c == '.')
}

/// The reconciliation, as one line.
fn describe(account: &str, currency: &str, done: &Reconciliation) -> String {
    if is_zero(&done.difference) {
        return format!("{account} agrees with the bank on {}; nothing posted", done.on);
    }
    let difference = trim_zeros(&done.difference);
    let signed = if difference.starts_with('-') { difference } else { format!("+{difference}") };
    format!("{account} reconciled on {}: {signed} {currency} posted as Unaccounted", done.on)
}

/// The days of the week before with nothing recorded, or nothing to say.
fn describe_gaps(days: &[String]) -> Option<String> {
    (!days.is_empty()).then(|| format!("nothing was recorded on {} - the difference may be there", days.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::{Reconciliation, describe, describe_gaps, is_zero};

    fn done(difference: &str) -> Reconciliation {
        Reconciliation {
            on: "2026-12-07".to_owned(),
            difference: difference.to_owned(),
        }
    }

    #[test]
    fn agreeing_books_post_nothing() {
        assert_eq!(
            describe("Wallet", "PYG", &done("0")),
            "Wallet agrees with the bank on 2026-12-07; nothing posted"
        );
        assert!(is_zero("0.000000000000000000"));
        assert!(is_zero("-0"));
        assert!(!is_zero("0.5"));
    }

    #[test]
    fn a_difference_is_said_with_its_sign() {
        assert_eq!(
            describe("Wallet", "PYG", &done("-5000.000000000000000000")),
            "Wallet reconciled on 2026-12-07: -5000 PYG posted as Unaccounted"
        );
        assert_eq!(
            describe("Card", "USD", &done("12.5")),
            "Card reconciled on 2026-12-07: +12.5 USD posted as Unaccounted"
        );
    }

    #[test]
    fn gaps_are_named_only_when_there_are_some() {
        assert_eq!(describe_gaps(&[]), None);
        assert_eq!(
            describe_gaps(&["2026-12-02".to_owned(), "2026-12-04".to_owned()]).as_deref(),
            Some("nothing was recorded on 2026-12-02, 2026-12-04 - the difference may be there")
        );
    }
}
