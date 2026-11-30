//! The services this one asks: the ledger, for the accounts and the money on
//! them, and the portfolio, for what the positions on them are worth.
//!
//! Each is a trait the rest of the service is written against, with two
//! implementations: one that calls the service over its contract, and one that
//! calls a service's own implementation of that contract in this process -
//! what the tests use, to get the contract's real answers without a socket.

use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use austeris_proto::ledger::v1::ledger_service_client::LedgerServiceClient;
use austeris_proto::ledger::v1::ledger_service_server::LedgerService;
use austeris_proto::ledger::v1::{GetBalancesRequest, ListAccountsRequest, RateAtRequest};
use austeris_proto::portfolio::v1::GetWorthRequest;
use austeris_proto::portfolio::v1::portfolio_service_client::PortfolioServiceClient;
use austeris_proto::portfolio::v1::portfolio_service_server::PortfolioService;
use chrono::NaiveDate;
use rust_decimal::Decimal;
use tonic::Status;
use tonic::transport::{Channel, Endpoint};
use uuid::Uuid;

/// An account of the person's, as the ledger lists it - in the order they
/// keep them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    /// Which one.
    pub id: Uuid,
    /// What the person calls it.
    pub name: String,
    /// `cash`, `bank`, `card`, `brokerage`, `crypto_wallet`, `deposit` or
    /// `loan`.
    pub kind: String,
    /// The currency its money is in.
    pub currency: String,
    /// Closed: nothing new happens on it.
    pub closed: bool,
}

/// The money on an account at the end of a day.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Money {
    /// Which account.
    pub account_id: Uuid,
    /// How much, in the account's currency.
    pub amount: Decimal,
    /// Less what is held on it.
    pub available: Decimal,
    /// `amount` in the currency asked for; `None` when no rate was known.
    pub converted: Option<Decimal>,
    /// `available` at the same rate.
    pub converted_available: Option<Decimal>,
    /// The rate was older than a long weekend.
    pub stale: bool,
}

/// What the ledger says about a person's money on a day.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Balances {
    /// One per account.
    pub accounts: Vec<Money>,
    /// The first day their books say anything about.
    pub since: Option<NaiveDate>,
}

/// What the positions on one account were worth.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Positions {
    /// Which account.
    pub account_id: Uuid,
    /// What the positions with a price add up to.
    pub value: Decimal,
    /// Tickers with no price, not in `value`.
    pub unvalued: Vec<String>,
    /// A price in `value` is older than its kind stays current for.
    pub stale: bool,
}

/// The ledger, as this service uses it.
pub trait Ledger: Send + Sync {
    /// The person's accounts, open ones first, in the order they keep them.
    fn accounts(&self, owner: Uuid) -> impl Future<Output = Result<Vec<Account>, Status>> + Send;
    /// The money on every account at the end of `as_of`, converted into
    /// `currency` where a rate is known.
    fn balances(&self, owner: Uuid, as_of: NaiveDate, currency: &str) -> impl Future<Output = Result<Balances, Status>> + Send;
    /// The rate from `base` into `quote` in force on a day, when one is known.
    fn rate(&self, base: &str, quote: &str, on: NaiveDate) -> impl Future<Output = Result<Option<Decimal>, Status>> + Send;
}

/// The portfolio, as this service uses it.
pub trait Portfolio: Send + Sync {
    /// What the positions on each account were worth at the end of `on` - now,
    /// when `None` - in `currency`.
    fn worth(&self, owner: Uuid, on: Option<NaiveDate>, currency: &str) -> impl Future<Output = Result<Vec<Positions>, Status>> + Send;
}

/// A service reached over its contract.
#[derive(Clone)]
pub struct Remote {
    channel: Channel,
}

impl Remote {
    /// A client that connects on first use.
    ///
    /// Lazy, because this service may start before the one it calls answers -
    /// in one process they come up side by side.
    ///
    /// # Errors
    ///
    /// Returns an error when the address is not one.
    pub fn connect_lazy(address: &str) -> Result<Self> {
        let channel = Endpoint::from_shared(address.to_owned())
            .with_context(|| format!("`{address}` is not an address"))?
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(60))
            .connect_lazy();
        Ok(Self { channel })
    }
}

/// A service's own implementation of its contract, called in this process.
pub struct Local<T>(pub Arc<T>);

impl<T> Clone for Local<T> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl Ledger for Remote {
    async fn accounts(&self, owner: Uuid) -> Result<Vec<Account>, Status> {
        let listed = LedgerServiceClient::new(self.channel.clone())
            .list_accounts(ListAccountsRequest { owner_id: owner.to_string() })
            .await?
            .into_inner();
        accounts(listed)
    }

    async fn balances(&self, owner: Uuid, as_of: NaiveDate, currency: &str) -> Result<Balances, Status> {
        let answered = LedgerServiceClient::new(self.channel.clone())
            .get_balances(balances_request(owner, as_of, currency))
            .await?
            .into_inner();
        balances(answered)
    }

    async fn rate(&self, base: &str, quote: &str, on: NaiveDate) -> Result<Option<Decimal>, Status> {
        let found = LedgerServiceClient::new(self.channel.clone())
            .rate_at(rate_request(base, quote, on))
            .await?
            .into_inner();
        rate(found)
    }
}

impl<T: LedgerService> Ledger for Local<T> {
    async fn accounts(&self, owner: Uuid) -> Result<Vec<Account>, Status> {
        let listed = self
            .0
            .list_accounts(tonic::Request::new(ListAccountsRequest { owner_id: owner.to_string() }))
            .await?
            .into_inner();
        accounts(listed)
    }

    async fn balances(&self, owner: Uuid, as_of: NaiveDate, currency: &str) -> Result<Balances, Status> {
        let answered = self
            .0
            .get_balances(tonic::Request::new(balances_request(owner, as_of, currency)))
            .await?
            .into_inner();
        balances(answered)
    }

    async fn rate(&self, base: &str, quote: &str, on: NaiveDate) -> Result<Option<Decimal>, Status> {
        let found = self.0.rate_at(tonic::Request::new(rate_request(base, quote, on))).await?.into_inner();
        rate(found)
    }
}

impl Portfolio for Remote {
    async fn worth(&self, owner: Uuid, on: Option<NaiveDate>, currency: &str) -> Result<Vec<Positions>, Status> {
        let answered = PortfolioServiceClient::new(self.channel.clone())
            .get_worth(worth_request(owner, on, currency))
            .await?
            .into_inner();
        positions(answered)
    }
}

impl<T: PortfolioService> Portfolio for Local<T> {
    async fn worth(&self, owner: Uuid, on: Option<NaiveDate>, currency: &str) -> Result<Vec<Positions>, Status> {
        let answered = self.0.get_worth(tonic::Request::new(worth_request(owner, on, currency))).await?.into_inner();
        positions(answered)
    }
}

/// No portfolio: an installation that has the module switched off.
#[derive(Debug, Clone, Copy)]
pub struct NoPortfolio;

impl Portfolio for NoPortfolio {
    fn worth(&self, _owner: Uuid, _on: Option<NaiveDate>, _currency: &str) -> impl Future<Output = Result<Vec<Positions>, Status>> + Send {
        std::future::ready(Ok(Vec::new()))
    }
}

fn balances_request(owner: Uuid, as_of: NaiveDate, currency: &str) -> GetBalancesRequest {
    GetBalancesRequest {
        owner_id: owner.to_string(),
        as_of: as_of.to_string(),
        in_currency: currency.to_owned(),
    }
}

fn rate_request(base: &str, quote: &str, on: NaiveDate) -> RateAtRequest {
    RateAtRequest {
        base: base.to_owned(),
        quote: quote.to_owned(),
        on: on.to_string(),
    }
}

fn worth_request(owner: Uuid, on: Option<NaiveDate>, currency: &str) -> GetWorthRequest {
    GetWorthRequest {
        owner_id: owner.to_string(),
        on: on.map(|day| day.to_string()).unwrap_or_default(),
        currency: currency.to_owned(),
    }
}

fn accounts(listed: austeris_proto::ledger::v1::ListAccountsResponse) -> Result<Vec<Account>, Status> {
    listed
        .accounts
        .into_iter()
        .map(|account| {
            Ok(Account {
                id: id(&account.id)?,
                name: account.name,
                kind: account.kind,
                currency: account.currency,
                closed: account.closed,
            })
        })
        .collect()
}

fn balances(answered: austeris_proto::ledger::v1::GetBalancesResponse) -> Result<Balances, Status> {
    let accounts = answered
        .balances
        .into_iter()
        .map(|balance| {
            Ok(Money {
                account_id: id(&balance.account_id)?,
                amount: number(&balance.amount)?,
                available: number(&balance.available)?,
                // Empty, never zero, when there was no rate: money that could
                // not be converted is not money worth nothing.
                converted: optional(&balance.converted, number)?,
                converted_available: optional(&balance.converted_available, number)?,
                stale: balance.rate_stale,
            })
        })
        .collect::<Result<_, Status>>()?;
    let since = optional(&answered.since, |day| {
        NaiveDate::from_str(day).map_err(|_| Status::internal(format!("the ledger's day `{day}` is not a date")))
    })?;
    Ok(Balances { accounts, since })
}

fn rate(found: austeris_proto::ledger::v1::RateAtResponse) -> Result<Option<Decimal>, Status> {
    found
        .rate
        .map(|found| {
            let stated = found.rate.ok_or_else(|| Status::internal("the ledger answered a rate without one"))?;
            number(&stated.rate)
        })
        .transpose()
}

fn positions(answered: austeris_proto::portfolio::v1::GetWorthResponse) -> Result<Vec<Positions>, Status> {
    answered
        .accounts
        .into_iter()
        .map(|account| {
            Ok(Positions {
                account_id: id(&account.account_id)?,
                value: number(&account.value)?,
                unvalued: account.unvalued,
                stale: account.stale,
            })
        })
        .collect()
}

/// A field the other side may leave empty.
fn optional<T>(raw: &str, read: impl Fn(&str) -> Result<T, Status>) -> Result<Option<T>, Status> {
    if raw.is_empty() { Ok(None) } else { read(raw).map(Some) }
}

/// A decimal the other side answered with.
fn number(raw: &str) -> Result<Decimal, Status> {
    Decimal::from_str(raw).map_err(|_| Status::internal(format!("`{raw}` came back as a number")))
}

/// An id the other side answered with.
fn id(raw: &str) -> Result<Uuid, Status> {
    raw.parse().map_err(|_| Status::internal(format!("`{raw}` came back as an id")))
}
