//! What this service answers with.

use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// What a person has, all of it, in one currency, at the end of a day - or
/// now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Worth {
    /// The day.
    pub on: NaiveDate,
    /// What it is in.
    pub currency: String,
    /// What every account worth more than nothing is worth: its money and the
    /// positions on it.
    #[serde(with = "rust_decimal::serde::str")]
    #[schema(value_type = String, example = "18250.40")]
    pub assets: Decimal,
    /// What every account worth less than nothing owes - a loan, a card's
    /// debt - as a positive amount.
    #[serde(with = "rust_decimal::serde::str")]
    #[schema(value_type = String, example = "4200")]
    pub liabilities: Decimal,
    /// `assets` less `liabilities`: what the person is worth.
    #[serde(with = "rust_decimal::serde::str")]
    #[schema(value_type = String, example = "14050.40")]
    pub net: Decimal,
    /// What is in neither for want of a rate or a price: a currency, a
    /// ticker - or `portfolio`, when the module did not answer. Named rather
    /// than dropped: a total that silently leaves money out looks like an
    /// answer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_out: Vec<String>,
    /// Something in it is at a rate or a price older than it stays current
    /// for.
    #[serde(default)]
    pub stale: bool,
}

/// One account, and what it is worth in the person's currency.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct AccountWorth {
    /// Which account.
    pub account_id: Uuid,
    /// What the person calls it.
    pub name: String,
    /// What its money is in.
    pub currency: String,
    /// Its money, in its own currency.
    #[serde(with = "rust_decimal::serde::str")]
    #[schema(value_type = String, example = "2500000")]
    pub balance: Decimal,
    /// Its money in the person's currency; absent when no rate was known.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "rust_decimal::serde::str_option")]
    #[schema(value_type = Option<String>, example = "420.17")]
    pub converted: Option<Decimal>,
    /// What the positions on it are worth, when it holds any.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "rust_decimal::serde::str_option")]
    #[schema(value_type = Option<String>, example = "612.35")]
    pub positions: Option<Decimal>,
    /// Its money and its positions, in the person's currency: what it adds
    /// to the total - less than nothing for an account that owes.
    #[serde(with = "rust_decimal::serde::str")]
    #[schema(value_type = String, example = "1032.52")]
    pub value: Decimal,
    /// What on it is not in `value`: its currency, when no rate was known;
    /// tickers with no price.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_out: Vec<String>,
    /// Closed: shown only while it still holds something.
    #[serde(default)]
    pub closed: bool,
}

/// The accounts of one kind, in the order the person keeps them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct AccountGroup {
    /// The kind: `cash`, `bank`, `card`, `brokerage`, `crypto_wallet`,
    /// `deposit` or `loan`.
    pub kind: String,
    /// What its accounts add up to, in the person's currency.
    #[serde(with = "rust_decimal::serde::str")]
    #[schema(value_type = String, example = "1032.52")]
    pub value: Decimal,
    /// Its accounts.
    pub accounts: Vec<AccountWorth>,
}

/// What the person had the last day they looked, before today.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Since {
    /// The last day before today the dashboard was opened.
    pub visit: NaiveDate,
    /// What the person was worth at the end of it, in today's currency.
    pub worth: Worth,
}

/// A bill to pay before the next payday.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct Bill {
    /// Stable identifier.
    pub id: Uuid,
    /// What it is.
    pub name: String,
    /// How much.
    #[serde(with = "rust_decimal::serde::str")]
    #[schema(value_type = String, example = "120")]
    pub amount: Decimal,
    /// In what.
    pub currency: String,
    /// When it is due.
    pub due_on: NaiveDate,
}

/// When the person is next paid, and what that leaves for each day until.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Payday {
    /// The day the money is expected.
    pub on: NaiveDate,
    /// Days from today until then; nothing or less once it has come.
    pub days: i64,
    /// What is expected to arrive, as the person said it.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "rust_decimal::serde::str_option")]
    #[schema(value_type = Option<String>, example = "1500")]
    pub amount: Option<Decimal>,
    /// The currency of `amount`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amount_currency: Option<String>,
    /// What the everyday accounts - cash, bank, card - have available now, in
    /// the person's currency.
    #[serde(with = "rust_decimal::serde::str")]
    #[schema(value_type = String, example = "640")]
    pub available: Decimal,
    /// What the bills due from today until payday add up to, in the person's
    /// currency.
    #[serde(with = "rust_decimal::serde::str")]
    #[schema(value_type = String, example = "120")]
    pub bills_total: Decimal,
    /// What is free to spend on each day until payday: what is available,
    /// less the bills, over the days left. Absent once payday has come.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "rust_decimal::serde::str_option")]
    #[schema(value_type = Option<String>, example = "104")]
    pub per_day: Option<Decimal>,
    /// The currency `available`, `bills_total` and `per_day` are in.
    pub currency: String,
    /// Every bill, by the day it is due - those before today or after payday
    /// are not in `bills_total`.
    pub bills: Vec<Bill>,
    /// What is not in `available` or `bills_total` for want of a rate.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_out: Vec<String>,
}

/// The first screen: what the person has now, how it is spread, what changed
/// since they last looked, and what is free until payday.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Overview {
    /// Whether the person chose the currency, or it is the one most of their
    /// accounts are in.
    pub chosen: bool,
    /// What they have now.
    pub worth: Worth,
    /// Their accounts by kind, each kind where its first account stands in
    /// their order; closed accounts holding nothing are left out.
    pub groups: Vec<AccountGroup>,
    /// What they had the last day they looked before today; absent the first
    /// time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<Since>,
    /// When they are next paid; absent until they say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payday: Option<Payday>,
}

/// What a person was worth, day by day.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct History {
    /// What every day is in.
    pub currency: String,
    /// One per day that has been worked out, oldest first. A day missing in
    /// the middle is one the books do not reach or one not yet worked out -
    /// drawn as a gap, never as a straight line across it.
    pub days: Vec<Worth>,
}
