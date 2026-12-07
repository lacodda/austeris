//! What this service stores.

use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// What kind of place money sits in.
///
/// The kinds differ in what they mean to a person, not in how they are posted
/// to: a card and a loan are both a balance that lines move. A loan simply
/// spends most of its life negative.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type, utoipa::ToSchema)]
#[sqlx(type_name = "account_kind", rename_all = "snake_case")]
#[serde(rename_all = "snake_case")]
pub enum AccountKind {
    /// Notes and coins.
    Cash,
    /// A current or savings account.
    Bank,
    /// A credit card: a balance that is usually owed rather than held.
    Card,
    /// A broker's account holding securities.
    Brokerage,
    /// A wallet holding crypto.
    CryptoWallet,
    /// Money placed for a term.
    Deposit,
    /// Money borrowed: a balance that is paid down rather than spent.
    Loan,
}

/// Where money sits.
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct Account {
    /// Stable identifier.
    pub id: Uuid,
    /// What kind of place this is.
    pub kind: AccountKind,
    /// What the person calls it.
    pub name: String,
    /// The currency it is denominated in. One per account: an account holding
    /// two has no balance anyone can state.
    pub currency: String,
    /// What was in it before austeris knew about it.
    ///
    /// A fact about the account rather than an entry: an opening balance is not
    /// a movement, and posting one would put money in reports of what was
    /// earned and spent.
    #[serde(with = "rust_decimal::serde::str")]
    #[schema(value_type = String, example = "1250.00")]
    pub opening_balance: Decimal,
    /// When it was closed, if it was. Closed rather than deleted: its entries
    /// are still true.
    pub closed_at: Option<DateTime<Utc>>,
}

/// Whether a category is money coming in or going out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type, utoipa::ToSchema)]
#[sqlx(type_name = "category_flow", rename_all = "lowercase")]
#[serde(rename_all = "lowercase")]
pub enum Flow {
    /// Money earned.
    Income,
    /// Money spent.
    Expense,
}

/// What money is earned from or spent on.
///
/// In bookkeeping terms an income or expense account: the other side of an
/// entry whose first side is an [`Account`]. That is why a line references one
/// or the other and never both.
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct Category {
    /// Stable identifier.
    pub id: Uuid,
    /// The category this one sits under; `None` is a root.
    pub parent_id: Option<Uuid>,
    /// Whether this is money in or out.
    pub flow: Flow,
    /// What the person calls it.
    pub name: String,
    /// What the ledger itself files under it, when it is one the ledger made.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub purpose: Option<Purpose>,
    /// The module that files money under it - `portfolio`, for trading fees -
    /// when it is one a module asked for. The person may rename or move it,
    /// and it stays the one the module files into.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub module: Option<String>,
}

/// Why the ledger keeps a category of its own.
///
/// Found by purpose rather than by name: the person may rename or move it, and
/// it stays the one the ledger files into.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type, utoipa::ToSchema)]
#[sqlx(type_name = "category_purpose", rename_all = "snake_case")]
#[serde(rename_all = "snake_case")]
pub enum Purpose {
    /// What exchanging money cost beyond the day's rate: the spread a bank or
    /// an exchange office kept, and any commission on top.
    ExchangeFees,
    /// Money the books missed, found by reconciling an account: what left it
    /// without a record, less what arrived without one.
    Unaccounted,
}

impl Purpose {
    /// The name the category is created under, before anyone renames it.
    #[must_use]
    pub fn default_name(self) -> &'static str {
        match self {
            Self::ExchangeFees => "Exchange fees",
            Self::Unaccounted => "Unaccounted",
        }
    }

    /// Whether it is money in or out.
    #[must_use]
    pub fn flow(self) -> Flow {
        match self {
            // Money out: a difference is nearly always spending nobody wrote
            // down, and money found instead is less of it.
            Self::ExchangeFees | Self::Unaccounted => Flow::Expense,
        }
    }
}

/// What a counterparty is, when the person has said.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type, utoipa::ToSchema)]
#[sqlx(type_name = "counterparty_kind", rename_all = "snake_case")]
#[serde(rename_all = "snake_case")]
pub enum CounterpartyKind {
    /// Somewhere things are bought: a supermarket, a pharmacy, a restaurant.
    Shop,
    /// Something paid for over time: a subscription, electricity, a phone line.
    Service,
    /// Someone: a friend paid back, a relative sent money.
    Person,
    /// An employer, a bank, the state - money that is neither bought nor owed
    /// to a person.
    Organisation,
}

/// Who money went to or came from.
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct Counterparty {
    /// Stable identifier.
    pub id: Uuid,
    /// What the person calls it.
    pub name: String,
    /// How it is written in a typed line after `@`: the name in lower case,
    /// without spaces or punctuation. Derived, never set.
    pub key: String,
    /// What it is; absent until the person says.
    pub kind: Option<CounterpartyKind>,
    /// What money spent here is usually for, so a typed line naming it can
    /// leave the category out.
    pub default_category_id: Option<Uuid>,
    /// Its tax number as its receipts print it - a Paraguayan RUC, as
    /// `80012345-6` - by which a receipt finds it whatever name it is printed
    /// under. Absent until a receipt or the person says.
    pub tax_id: Option<String>,
}

/// A tax number as it is kept: upper case, without the spaces and dots it is
/// sometimes printed with - `80.012.345-6` is `80012345-6`. `None` for
/// anything that is not one: letters and digits, in parts joined by dashes.
#[must_use]
pub fn tax_id(raw: &str) -> Option<String> {
    let kept: String = raw
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '.')
        .map(|c| c.to_ascii_uppercase())
        .collect();
    let well_formed = !kept.is_empty()
        && kept
            .split('-')
            .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit() || c.is_ascii_uppercase()));
    well_formed.then_some(kept)
}

/// A counterparty, as an entry names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct CounterpartyRef {
    /// Which one.
    pub id: Uuid,
    /// What the person calls it.
    pub name: String,
}

/// Where something happened: a country, and a city in it when one was said.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct Place {
    /// Stable identifier.
    pub id: Uuid,
    /// ISO 3166-1 alpha-2, as `PY`.
    pub country: String,
    /// The city, when one was said.
    pub city: Option<String>,
}

/// One of the person's own labels across categories.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct Tag {
    /// Stable identifier.
    pub id: Uuid,
    /// The label, as written after `#`.
    pub name: String,
}

/// Whether the bank has posted an entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type, utoipa::ToSchema)]
#[sqlx(type_name = "entry_status", rename_all = "snake_case")]
#[serde(rename_all = "snake_case")]
pub enum EntryStatus {
    /// The money has left but the bank has not posted it: a card payment's
    /// hold. Not in the balance yet, already out of what is available.
    Pending,
    /// Posted. What every entry a person records is, unless they say it is
    /// held.
    Cleared,
}

/// One movement, whatever its shape.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Entry {
    /// Stable identifier.
    pub id: Uuid,
    /// The day the money moved, not the instant it was recorded.
    pub occurred_on: NaiveDate,
    /// Whether the bank has posted it.
    pub status: EntryStatus,
    /// The day the bank posted it; absent while it is held.
    pub cleared_on: Option<NaiveDate>,
    /// What the person would call it: the shop, the payee, "salary".
    pub description: String,
    /// Which module produced it, or `None` when a person did.
    pub source: Option<String>,
    /// Kept by the module that produced it: its day, description and lines
    /// change only there - a trade's money is what the trade says - and it is
    /// deleted only by taking the trade back.
    pub kept: bool,
    /// Who the money went to or came from.
    pub counterparty: Option<CounterpartyRef>,
    /// Where it happened.
    pub place: Option<Place>,
    /// The person's labels on it, in alphabetical order.
    pub tags: Vec<String>,
    /// The sides of the movement. They sum to zero in every currency.
    pub lines: Vec<Line>,
    /// The files kept with it - a photo of the receipt, the bank's PDF - in
    /// the order they were attached. What each is, not the file itself.
    pub attachments: Vec<Attachment>,
}

impl Entry {
    /// A draft: money recorded before it was said what it was for - a line of
    /// it is not sorted yet.
    #[must_use]
    pub fn unsorted(&self) -> bool {
        self.lines.iter().any(|line| line.side == LineSide::Unsorted)
    }

    /// What the entry is "for", as a person would state it.
    ///
    /// The positive lines of one currency: the money that arrived somewhere.
    /// Derived rather than stored, because a total kept beside the lines is a
    /// second copy of the same truth and the first edit parts them.
    #[must_use]
    pub fn total(&self, currency: &str) -> Decimal {
        self.lines
            .iter()
            .filter(|line| line.currency == currency && line.amount.is_sign_positive())
            .map(|line| line.amount)
            .sum()
    }

    /// Every currency the entry touches, in the order its lines first name them.
    #[must_use]
    pub fn currencies(&self) -> Vec<String> {
        let mut seen: Vec<String> = Vec::new();
        for line in &self.lines {
            if !seen.iter().any(|c| c == &line.currency) {
                seen.push(line.currency.clone());
            }
        }
        seen
    }
}

/// What a line is attributed to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type, utoipa::ToSchema)]
#[sqlx(type_name = "line_side", rename_all = "snake_case")]
#[serde(rename_all = "snake_case")]
pub enum LineSide {
    /// Money moving in or out of an account, in the account's currency.
    Account,
    /// Money earned from or spent on a category.
    Category,
    /// Money changing currency. An exchange has two of these: one currency
    /// goes in, another comes out, and each still sums to zero on its own.
    Conversion,
    /// Money that became something a module holds - a coin, a share - or came
    /// back from one. Which thing is the module's to know; an entry with one
    /// is kept by the module that posted it.
    Holding,
    /// Money spent or earned, on what not yet said: a draft's other side,
    /// recorded at the till and sorted later. Given a category, it becomes a
    /// category line.
    Unsorted,
}

/// One side of a movement.
///
/// Signed: money leaving an account is negative there and positive on the
/// category it went to, and the two cancel.
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct Line {
    /// Stable identifier.
    pub id: Uuid,
    /// What this line is attributed to.
    pub side: LineSide,
    /// The account this side moves, when it is an account.
    pub account_id: Option<Uuid>,
    /// The category this side is attributed to, when it is a category.
    pub category_id: Option<Uuid>,
    /// The signed amount. Serialized as a string: a JSON number reaching a
    /// browser is an IEEE double, and the value is lost before it renders
    /// (ADR 0004).
    #[serde(with = "rust_decimal::serde::str")]
    #[schema(value_type = String, example = "-45000.00")]
    pub amount: Decimal,
    /// What this line is in.
    pub currency: String,
    /// What this side was for, when the entry's own description is not enough.
    pub note: String,
}

/// What money was spent on and earned from, gathered by one of the things an
/// entry says about itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum GroupBy {
    /// Each category: what the money went on.
    Category,
    /// Each tag. An entry with two tags counts under both, so the groups add
    /// up to more than was spent.
    Tag,
    /// Each counterparty: who got how much, and who paid how much.
    Counterparty,
    /// Each place, a city or a country as a whole.
    Place,
    /// Each country, however many cities in it.
    Country,
}

/// One group of a [`GroupBy`]: everything filed under one category, tag,
/// counterparty, place or country.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Group {
    /// The category, tag, counterparty or place; absent for a country, which
    /// is its code, and for the group of entries that name none.
    pub id: Option<Uuid>,
    /// What it is called - for a place, the city and its country; absent for
    /// the group of entries that name none, which is reported rather than left
    /// out, so the groups account for every line.
    pub name: Option<String>,
    /// One per currency the group's money moved in, never added across them.
    pub amounts: Vec<Flowed>,
    /// The same money in one currency, when one was asked for: each line at
    /// the rate of its own day, never today's rate on last year's money.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub converted: Option<Converted>,
}

/// What was spent and earned, in one currency, each line at the rate in force
/// on the day it happened.
///
/// A guarani spent in March is worth what a guarani was worth in March: a
/// year of spending converted at today's rate is a number nobody spent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Converted {
    /// What it is in.
    pub currency: String,
    /// What was spent, converted.
    #[serde(with = "rust_decimal::serde::str")]
    #[schema(value_type = String, example = "212.40")]
    pub spent: Decimal,
    /// What was earned, converted.
    #[serde(with = "rust_decimal::serde::str")]
    #[schema(value_type = String, example = "1500")]
    pub earned: Decimal,
    /// Currencies some of whose lines had no rate on their day, and so are
    /// *not* in `spent` and `earned`. Named rather than dropped: a total that
    /// silently leaves money out looks like an answer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unconverted: Vec<String>,
    /// Currencies some of whose lines were converted at a rate older than a
    /// long weekend by their day.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stale: Vec<String>,
}

/// What was spent and earned in one calendar month.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Month {
    /// The month, as `YYYY-MM`.
    #[schema(example = "2026-11")]
    pub month: String,
    /// One per currency money moved in; empty for a month in which nothing
    /// was spent or earned - which is not the same as a month of zeroes, and
    /// is drawn as a gap.
    pub amounts: Vec<Flowed>,
    /// The same in one currency, when one was asked for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub converted: Option<Converted>,
}

/// What was spent and earned in one currency.
///
/// Read from the lines on categories, which is what money was for: a transfer
/// between a person's own accounts moves nothing here, and an exchange's fee
/// is spending like any other.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Flowed {
    /// What it is in.
    pub currency: String,
    /// Lines on expense categories: what was spent, less what came back as
    /// refunds.
    #[serde(with = "rust_decimal::serde::str")]
    #[schema(value_type = String, example = "1250000")]
    pub spent: Decimal,
    /// Lines on income categories, as a positive amount: what was earned.
    #[serde(with = "rust_decimal::serde::str")]
    #[schema(value_type = String, example = "0")]
    pub earned: Decimal,
}

/// What one currency was worth in another on a day.
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct ExchangeRate {
    /// The currency being priced.
    pub base_currency: String,
    /// The currency it is priced in.
    pub quote_currency: String,
    /// The day the rate applies to.
    pub on_date: NaiveDate,
    /// How many of `quote` one `base` buys.
    #[serde(with = "rust_decimal::serde::str")]
    #[schema(value_type = String, example = "0.00013")]
    pub rate: Decimal,
    /// Where it came from: a source's name, or `manual`.
    pub source: String,
}

/// How old a rate may be before it is called stale, in days before the day it
/// is used for - the line's one number for it (`austeris_common::freshness`).
pub const STALE_AFTER_DAYS: i64 = austeris_common::freshness::DAILY_RATE_DAYS;

/// The rate that applies on a day, and how old it was by then.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct RateInForce {
    /// The currency being priced.
    pub base_currency: String,
    /// The currency it is priced in.
    pub quote_currency: String,
    /// How many of `quote` one `base` buys.
    #[serde(with = "rust_decimal::serde::str")]
    #[schema(value_type = String, example = "5900.28")]
    pub rate: Decimal,
    /// The day the rate was set for - not the day it was asked for.
    pub on_date: NaiveDate,
    /// Where it came from: a source's name, `manual`, or two of those joined
    /// through a third currency when no rate for the pair itself was known.
    pub source: String,
    /// Days between `on_date` and the day it was asked for.
    pub age_days: i64,
    /// Older than [`STALE_AFTER_DAYS`]. Said outright rather than left to each
    /// reader to work out: a stale rate shown as a plain number is read as
    /// today's.
    pub stale: bool,
}

impl RateInForce {
    /// A recorded rate, as it stands on `asked_for`.
    #[must_use]
    pub fn new(rate: ExchangeRate, asked_for: NaiveDate) -> Self {
        let age_days = (asked_for - rate.on_date).num_days().max(0);
        Self {
            base_currency: rate.base_currency,
            quote_currency: rate.quote_currency,
            rate: rate.rate,
            on_date: rate.on_date,
            source: rate.source,
            age_days,
            stale: age_days > STALE_AFTER_DAYS,
        }
    }
}

/// What an account holds, as its lines add up.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Balance {
    /// Which account.
    pub account_id: Uuid,
    /// What the person calls it.
    pub name: String,
    /// What it is denominated in.
    pub currency: String,
    /// Opening balance plus every line the bank had posted by the end of the
    /// day, in the account's own currency - the number its statement shows.
    #[serde(with = "rust_decimal::serde::str")]
    #[schema(value_type = String, example = "1250.00")]
    pub amount: Decimal,
    /// The balance less what is held on it: money that has left and not been
    /// posted. Money held on its way *in* is not added - it is not available
    /// until it arrives, which is how a bank counts it too.
    #[serde(with = "rust_decimal::serde::str")]
    #[schema(value_type = String, example = "1180.00")]
    pub available: Decimal,
    /// `amount`, converted to the currency asked for; absent when no rate for
    /// the day was available. Absent rather than zero or equal to `amount`:
    /// either would be a number someone could add up.
    #[serde(skip_serializing_if = "Option::is_none", with = "converted")]
    #[schema(value_type = Option<String>, example = "0.16")]
    pub converted: Option<Decimal>,
    /// `available`, converted at the same rate; absent exactly when
    /// `converted` is.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "converted")]
    #[schema(value_type = Option<String>, example = "0.15")]
    pub converted_available: Option<Decimal>,
    /// The rate `converted` was worked out at, with its age.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rate_used: Option<RateInForce>,
    /// The latest reconciliation on or before the day, when there is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reconciled: Option<Reconciled>,
}

/// The day an account was last reconciled, and whether the books still agree.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Reconciled {
    /// The day the balance was read.
    pub on: NaiveDate,
    /// What the person read: the account's posted balance that day.
    #[serde(with = "rust_decimal::serde::str")]
    #[schema(value_type = String, example = "1250.00")]
    pub balance: Decimal,
    /// The books' balance at the end of that day now, less what was read.
    /// Zero while nothing on or before the day has changed since; otherwise
    /// how far an entry recorded, changed or deleted since has moved it.
    #[serde(with = "rust_decimal::serde::str")]
    #[schema(value_type = String, example = "0")]
    pub off_by: Decimal,
}

/// A balance a person read off their bank, and what the books did about it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Reconciliation {
    /// Stable identifier.
    pub id: Uuid,
    /// Which account.
    pub account_id: Uuid,
    /// The day the balance was read.
    pub on: NaiveDate,
    /// What the person read: the account's posted balance at the end of that
    /// day, held payments not taken off.
    #[serde(with = "rust_decimal::serde::str")]
    #[schema(value_type = String, example = "1250.00")]
    pub balance: Decimal,
    /// What the books were off by when it was read: `balance` less their
    /// balance then. Posted as an entry the same day, unless it was zero.
    #[serde(with = "rust_decimal::serde::str")]
    #[schema(value_type = String, example = "-30.00")]
    pub difference: Decimal,
    /// The entry that posted the difference, while it is in the books - not
    /// when it was deleted, or there was nothing to post.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entry_id: Option<Uuid>,
    /// The books' balance at the end of the day now, less `balance`: zero
    /// while nothing on or before the day has changed since.
    #[serde(with = "rust_decimal::serde::str")]
    #[schema(value_type = String, example = "0")]
    pub off_by: Decimal,
    /// When it was recorded.
    pub created_at: DateTime<Utc>,
}

/// An account's balance at the end of a day.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct AccountDay {
    /// The day.
    pub on: NaiveDate,
    /// Opening balance plus every line posted by the end of it, in the
    /// account's currency.
    #[serde(with = "rust_decimal::serde::str")]
    #[schema(value_type = String, example = "1250.00")]
    pub balance: Decimal,
}

/// A button that records the same payment again: from one account, on one
/// category, usually for the same amount.
///
/// Kept by what it points at rather than as a typed line: a category or a
/// counterparty renamed next month is still the one the button means, where a
/// line saying `food` would stop working the day "food" became "groceries".
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Template {
    /// Stable identifier.
    pub id: Uuid,
    /// What the button says.
    pub name: String,
    /// The account the money leaves or arrives in.
    pub account_id: Uuid,
    /// What it is for.
    pub category_id: Uuid,
    /// Which way the money goes: the category's own.
    pub flow: Flow,
    /// How much, in `currency`. Absent when it is asked for each time - the
    /// same shop, a different receipt.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "converted")]
    #[schema(value_type = Option<String>, example = "15000")]
    pub amount: Option<Decimal>,
    /// What the amount is in: the account's currency, or the one a payment
    /// from it is charged in - converted at the day's rate when it is used.
    pub currency: String,
    /// What the entries it records are called.
    pub description: String,
    /// Who the money goes to or comes from.
    pub counterparty: Option<CounterpartyRef>,
    /// Where it happens.
    pub place: Option<Place>,
    /// The labels each entry carries, in alphabetical order.
    pub tags: Vec<String>,
    /// Each entry is held rather than posted: a fuel pump's pre-authorisation.
    pub pending: bool,
}

/// A file kept with an entry: what it is, without its bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct Attachment {
    /// Stable identifier; its content is read by it.
    pub id: Uuid,
    /// The file's name, as it was uploaded.
    pub name: String,
    /// What the file is, as read from its bytes: `image/jpeg`,
    /// `application/pdf`.
    pub media_type: String,
    /// How large it is, in bytes.
    pub size: i64,
    /// When it was attached.
    pub created_at: DateTime<Utc>,
}

/// Who changed an entry, as its history recorded it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Who {
    /// A person, a module, or something outside austeris.
    pub kind: WhoKind,
    /// The person, when it was one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub person_id: Option<Uuid>,
    /// The module's name, when it was one and it gave its name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub module: Option<String>,
}

/// What kind of writer changed an entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type, utoipa::ToSchema)]
#[sqlx(type_name = "revision_actor", rename_all = "snake_case")]
#[serde(rename_all = "snake_case")]
pub enum WhoKind {
    /// A person, through austeris.
    Person,
    /// A module, posting for a person.
    Module,
    /// A write to the database that did not come through austeris: psql, a
    /// script. Recorded all the same - an entry changed that way is changed.
    Outside,
}

/// What happened to an entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type, utoipa::ToSchema)]
#[sqlx(type_name = "revision_action", rename_all = "snake_case")]
#[serde(rename_all = "snake_case")]
pub enum RevisionAction {
    /// It was recorded.
    Created,
    /// Something about it changed; `changed` says what.
    Changed,
    /// It was deleted, and went to the trash.
    Deleted,
    /// It came back from the trash.
    Restored,
}

/// A part of an entry a change can touch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EntryField {
    /// The day the money moved.
    OccurredOn,
    /// What it is called.
    Description,
    /// Whether, and when, the bank posted it.
    Status,
    /// Who the money went to or came from.
    Counterparty,
    /// Where it happened.
    Place,
    /// Its labels.
    Tags,
    /// Its sides: the money itself.
    Lines,
    /// The files kept with it.
    Attachments,
}

/// One thing that happened to an entry: when, by whom, and what it was before
/// and after.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct Revision {
    /// The revision's place in the order things happened.
    pub id: i64,
    /// When.
    pub at: DateTime<Utc>,
    /// What happened.
    pub action: RevisionAction,
    /// Who did it.
    pub who: Who,
    /// What a change changed, in the order an entry is read. Empty for the
    /// other actions, which are about the whole entry.
    pub changed: Vec<EntryField>,
    /// The entry as it was; absent when it did not exist yet.
    pub before: Option<Entry>,
    /// The entry as it became; absent when it was deleted.
    pub after: Option<Entry>,
}

/// An entry in the trash.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct TrashedEntry {
    /// The entry as it was when it was deleted, with the files that go back
    /// with it.
    pub entry: Entry,
    /// When it was deleted.
    pub deleted_at: DateTime<Utc>,
    /// Who deleted it.
    pub who: Who,
    /// When it is erased for good, with its history and its files, unless it
    /// is restored first.
    pub erased_after: DateTime<Utc>,
}

/// A file taken off an entry that is still in the books.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct TrashedAttachment {
    /// The file.
    pub attachment: Attachment,
    /// The entry it was taken off, which it goes back to.
    pub entry_id: Uuid,
    /// What that entry is called: its description, or who it was with.
    pub entry_title: String,
    /// The day that entry's money moved.
    pub entry_occurred_on: NaiveDate,
    /// When it was taken off.
    pub removed_at: DateTime<Utc>,
    /// When it is erased for good, unless it is restored first.
    pub erased_after: DateTime<Utc>,
}

/// What is in the trash: deleted entries, and files taken off entries.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct Trash {
    /// How many days the trash keeps what is put in it before erasing it.
    pub keep_days: i32,
    /// Deleted entries, the most recently deleted first.
    pub entries: Vec<TrashedEntry>,
    /// Files taken off entries still in the books, the most recently taken
    /// off first. A deleted entry's files are with the entry instead.
    pub attachments: Vec<TrashedAttachment>,
}

/// `Option<Decimal>` as a string, or absent.
///
/// `rust_decimal::serde::str` does not cover the `Option`, and the derive needs
/// a module that does - a number here would be a double by the time a browser
/// renders it, which is the whole point of ADR 0004.
mod converted {
    use rust_decimal::Decimal;
    use serde::{Deserialize, Deserializer, Serializer};

    // `&Option<T>` rather than `Option<&T>`: this signature is what serde's
    // `with` attribute calls, not one we choose.
    #[allow(clippy::ref_option)]
    pub fn serialize<S: Serializer>(value: &Option<Decimal>, serializer: S) -> Result<S::Ok, S::Error> {
        match value {
            Some(decimal) => serializer.serialize_str(&decimal.to_string()),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Decimal>, D::Error> {
        let raw = Option::<String>::deserialize(deserializer)?;
        raw.map(|text| text.parse().map_err(serde::de::Error::custom)).transpose()
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::{Entry, Line};
    use rust_decimal::Decimal;
    use uuid::Uuid;

    fn line(amount: &str, currency: &str) -> Line {
        Line {
            id: Uuid::nil(),
            side: super::LineSide::Account,
            account_id: None,
            category_id: None,
            amount: Decimal::from_str(amount).expect("a decimal"),
            currency: currency.to_owned(),
            note: String::new(),
        }
    }

    fn entry(lines: Vec<Line>) -> Entry {
        let day = chrono::NaiveDate::from_ymd_opt(2026, 9, 17).expect("a date");
        Entry {
            id: Uuid::nil(),
            occurred_on: day,
            status: super::EntryStatus::Cleared,
            cleared_on: Some(day),
            description: String::new(),
            source: None,
            kept: false,
            counterparty: None,
            place: None,
            tags: Vec::new(),
            lines,
            attachments: Vec::new(),
        }
    }

    #[test]
    fn the_total_is_what_arrived_not_what_moved_in_both_directions() {
        // Summing every line gives zero, which is the one number an entry's
        // total must never be.
        let entry = entry(vec![line("-45000", "PYG"), line("45000", "PYG")]);
        assert_eq!(entry.total("PYG"), Decimal::from(45_000));
    }

    #[test]
    fn a_rate_is_stale_only_once_it_is_older_than_a_long_weekend() {
        let rate = |on: u32| super::ExchangeRate {
            base_currency: "USD".to_owned(),
            quote_currency: "PYG".to_owned(),
            on_date: chrono::NaiveDate::from_ymd_opt(2026, 9, on).expect("a date"),
            rate: Decimal::from(5_900),
            source: "bcp".to_owned(),
        };
        let monday = chrono::NaiveDate::from_ymd_opt(2026, 9, 28).expect("a date");

        // Friday's rate on Monday is the ordinary case, and so is Thursday's
        // after a Friday holiday.
        let friday = super::RateInForce::new(rate(25), monday);
        assert_eq!((friday.age_days, friday.stale), (3, false));
        let thursday = super::RateInForce::new(rate(24), monday);
        assert_eq!((thursday.age_days, thursday.stale), (4, false));

        // A day more, and nothing has arrived for longer than any calendar
        // explains.
        let wednesday = super::RateInForce::new(rate(23), monday);
        assert_eq!((wednesday.age_days, wednesday.stale), (5, true));
    }

    #[test]
    fn a_tax_number_is_kept_one_way_however_it_was_printed() {
        assert_eq!(super::tax_id("80012345-6").as_deref(), Some("80012345-6"));
        assert_eq!(super::tax_id(" 80.012.345-6 ").as_deref(), Some("80012345-6"));
        assert_eq!(super::tax_id("ab123").as_deref(), Some("AB123"));
        for bad in ["", "-", "800-", "80012345--6", "800/12", "Ñ1"] {
            assert_eq!(super::tax_id(bad), None, "`{bad}` was taken for a tax number");
        }
    }

    #[test]
    fn a_split_receipt_totals_the_whole_receipt() {
        // One payment, three categories: the total is the payment, not any one
        // of the parts.
        let entry = entry(vec![line("-50000", "PYG"), line("20000", "PYG"), line("20000", "PYG"), line("10000", "PYG")]);
        assert_eq!(entry.total("PYG"), Decimal::from(50_000));
    }

    #[test]
    fn each_currency_of_an_exchange_totals_on_its_own() {
        // Buying 10 USD for 75000 PYG: the wallet gives PYG to the conversion,
        // the conversion gives USD to the dollar account. Neither total is the
        // other converted - the entry states both, which is what makes the
        // rate a fact of the entry rather than a conversion applied while
        // reading.
        let entry = entry(vec![line("-75000", "PYG"), line("75000", "PYG"), line("-10", "USD"), line("10", "USD")]);
        assert_eq!(entry.total("PYG"), Decimal::from(75_000));
        assert_eq!(entry.total("USD"), Decimal::from(10));
        assert_eq!(entry.currencies(), vec!["PYG".to_owned(), "USD".to_owned()]);
    }
}
