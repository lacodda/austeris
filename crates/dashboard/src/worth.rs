//! Adding up what a person has: every account's money at the ledger's rate,
//! and the positions on it at the portfolio's prices, in one currency.
//!
//! An account counts by what it is worth, not by its kind: a loan owes and a
//! card in credit holds, and a bank account overdrawn owes as much as a loan
//! does. So liabilities are the accounts worth less than nothing, assets the
//! rest - and nothing is counted twice, because the money beside a position is
//! the account's balance and the position's worth is the portfolio's.

use std::collections::HashMap;

use chrono::NaiveDate;
use rust_decimal::Decimal;
use tonic::Status;
use uuid::Uuid;

use crate::model::{AccountGroup, AccountWorth, Worth};
use crate::peers::{Account, Ledger, Portfolio, Positions};

/// The name a module that did not answer is left out under.
pub const PORTFOLIO: &str = "portfolio";

/// How many places an amount here carries: the scale the ledger converts to.
const SCALE: u32 = 18;

/// What a day's worth was worked out from, and what it came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Day {
    /// The totals.
    pub worth: Worth,
    /// Every account, in the person's order.
    pub accounts: Vec<(Account, AccountWorth)>,
    /// What is available on each account - its money less what is held on
    /// it - in the person's currency, when a rate was known.
    pub available: HashMap<Uuid, Option<Decimal>>,
    /// The first day the books say anything about.
    pub since: Option<NaiveDate>,
}

/// What a person had at the end of `on`, or now when `today` is the day and
/// `now` is set - the latest prices rather than the day's last.
///
/// # Errors
///
/// Returns the ledger's status when it does not answer: without the money
/// there is no worth to speak of. A portfolio that does not answer leaves its
/// positions out, by name.
pub async fn of_day<L: Ledger, P: Portfolio>(
    ledger: &L,
    portfolio: &P,
    accounts: &[Account],
    owner: Uuid,
    on: NaiveDate,
    now: bool,
    currency: &str,
) -> Result<Day, Status> {
    let balances = ledger.balances(owner, on, currency).await?;
    let (positions, portfolio_answered) = match portfolio.worth(owner, (!now).then_some(on), currency).await {
        Ok(positions) => (positions, true),
        Err(status) => {
            tracing::warn!(error = status.message(), "the portfolio did not answer; its positions are left out");
            (Vec::new(), false)
        }
    };

    let mut assets = Decimal::ZERO;
    let mut liabilities = Decimal::ZERO;
    let mut left_out: Vec<String> = Vec::new();
    let mut stale = false;
    let mut valued = Vec::with_capacity(accounts.len());
    let mut available = HashMap::with_capacity(accounts.len());
    for account in accounts {
        let money = balances.accounts.iter().find(|money| money.account_id == account.id);
        let held: Option<&Positions> = positions.iter().find(|held| held.account_id == account.id);
        let balance = money.map_or(Decimal::ZERO, |money| money.amount);
        let converted = money.and_then(|money| money.converted);
        available.insert(account.id, money.map_or(Some(Decimal::ZERO), |money| money.converted_available));
        let mut missing = Vec::new();
        if converted.is_none() && !balance.is_zero() {
            missing.push(account.currency.clone());
        }
        stale |= money.is_some_and(|money| money.stale && !balance.is_zero());
        if let Some(held) = held {
            missing.extend(held.unvalued.iter().cloned());
            stale |= held.stale;
        }
        let value = (converted.unwrap_or(Decimal::ZERO) + held.map_or(Decimal::ZERO, |held| held.value)).round_dp(SCALE);
        if value.is_sign_negative() {
            liabilities -= value;
        } else {
            assets += value;
        }
        for item in &missing {
            if !left_out.contains(item) {
                left_out.push(item.clone());
            }
        }
        valued.push((
            account.clone(),
            AccountWorth {
                account_id: account.id,
                name: account.name.clone(),
                currency: account.currency.clone(),
                balance: balance.normalize(),
                converted: converted.map(|amount| amount.normalize()),
                positions: held.map(|held| held.value.normalize()),
                value: value.normalize(),
                left_out: missing,
                closed: account.closed,
            },
        ));
    }
    if !portfolio_answered {
        left_out.push(PORTFOLIO.to_owned());
    }
    left_out.sort();

    let assets = assets.round_dp(SCALE).normalize();
    let liabilities = liabilities.round_dp(SCALE).normalize();
    Ok(Day {
        worth: Worth {
            on,
            currency: currency.to_owned(),
            assets,
            liabilities,
            net: (assets - liabilities).normalize(),
            left_out,
            stale,
        },
        accounts: valued,
        available,
        since: balances.since,
    })
}

/// The accounts by kind, each kind where its first account stands in the
/// person's order, and the accounts of a kind in that order. A closed account
/// holding nothing is history, not money, and is left out.
#[must_use]
pub fn groups(accounts: &[(Account, AccountWorth)]) -> Vec<AccountGroup> {
    let mut groups: Vec<AccountGroup> = Vec::new();
    for (account, worth) in accounts {
        if account.closed && worth.balance.is_zero() && worth.positions.is_none_or(|value| value.is_zero()) {
            continue;
        }
        let at = if let Some(at) = groups.iter().position(|group| group.kind == account.kind) {
            at
        } else {
            groups.push(AccountGroup {
                kind: account.kind.clone(),
                value: Decimal::ZERO,
                accounts: Vec::new(),
            });
            groups.len() - 1
        };
        let group = &mut groups[at];
        group.value = (group.value + worth.value).normalize();
        group.accounts.push(worth.clone());
    }
    groups
}

/// The currency most of a person's open accounts are in - what their money
/// means something in until they choose. Alphabetical among equals, so the
/// answer does not change with the order the ledger lists them in; dollars
/// when they have no account yet.
#[must_use]
pub fn commonest_currency(accounts: &[Account]) -> String {
    let mut count: Vec<(String, usize)> = Vec::new();
    for account in accounts.iter().filter(|account| !account.closed) {
        match count.iter_mut().find(|(currency, _)| *currency == account.currency) {
            Some((_, n)) => *n += 1,
            None => count.push((account.currency.clone(), 1)),
        }
    }
    count.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    count.into_iter().next().map_or_else(|| "USD".to_owned(), |(currency, _)| currency)
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use rust_decimal::Decimal;
    use uuid::Uuid;

    use super::{commonest_currency, groups};
    use crate::model::AccountWorth;
    use crate::peers::Account;

    fn account(kind: &str, currency: &str, closed: bool) -> Account {
        Account {
            id: Uuid::new_v4(),
            name: format!("{kind} {currency}"),
            kind: kind.to_owned(),
            currency: currency.to_owned(),
            closed,
        }
    }

    fn worth(account: &Account, value: &str) -> AccountWorth {
        let value = Decimal::from_str(value).expect("a decimal");
        AccountWorth {
            account_id: account.id,
            name: account.name.clone(),
            currency: account.currency.clone(),
            balance: value,
            converted: Some(value),
            positions: None,
            value,
            left_out: Vec::new(),
            closed: account.closed,
        }
    }

    #[test]
    fn groups_stand_where_their_first_account_stands() {
        let wallet = account("crypto_wallet", "BTC", false);
        let cash = account("cash", "PYG", false);
        let second_wallet = account("crypto_wallet", "USDT", false);
        let shut = account("bank", "USD", true);
        let listed = [
            (wallet.clone(), worth(&wallet, "100")),
            (cash.clone(), worth(&cash, "20")),
            (second_wallet.clone(), worth(&second_wallet, "5")),
            (shut.clone(), worth(&shut, "0")),
        ];
        let grouped = groups(&listed);
        let kinds: Vec<&str> = grouped.iter().map(|group| group.kind.as_str()).collect();
        assert_eq!(kinds, ["crypto_wallet", "cash"], "a closed account holding nothing made a group");
        assert_eq!(grouped[0].value, Decimal::from(105));
        assert_eq!(grouped[0].accounts.len(), 2);
    }

    #[test]
    fn the_commonest_currency_is_the_one_most_open_accounts_are_in() {
        let accounts = [
            account("cash", "PYG", false),
            account("bank", "USD", false),
            account("bank", "PYG", false),
            account("bank", "EUR", true),
            account("bank", "EUR", true),
        ];
        assert_eq!(commonest_currency(&accounts), "PYG");
        assert_eq!(commonest_currency(&[]), "USD");
        // Among equals, by name - not by the order they were listed in.
        assert_eq!(commonest_currency(&[account("bank", "USD", false), account("bank", "EUR", false)]), "EUR");
    }
}
