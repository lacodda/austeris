//! Asking every source for what it knows, and handing the rates on.
//!
//! A refresh asks each source that is switched on, records what answered, and
//! reports what did not - one source failing costs its own prices and nothing
//! else. In 2025 there was one source, it went down, and prices simply stopped
//! accruing with nothing saying so.
//!
//! Official exchange rates go one step further: the ledger keeps the rates it
//! values money at, so each table recorded here is also handed to it over its
//! contract (ADR 0009). The ledger never asks for them - the core knows no
//! module - which is why this side pushes.
//!
//! So do the days crypto closed at. A wallet kept in BTC, or an exchange's cash
//! in USDT, is an account in a currency no central bank publishes, and the
//! ledger can add it into a total only at a rate it keeps. Each ended day's
//! last price becomes that day's rate (ADR 0020): a close, never an intraday
//! price, because a rate the ledger has recorded for a day is never replaced.

use std::time::Duration;

use anyhow::{Context, Result};
use austeris_proto::ledger::v1::ledger_service_client::LedgerServiceClient;
use austeris_proto::ledger::v1::{Rate, RecordRatesRequest};
use chrono::{Days, NaiveDate, NaiveTime, Utc};
use serde::Serialize;
use sqlx::PgPool;
use tonic::transport::{Channel, Endpoint};

use crate::fx::{Bcp, Cbr, RateSource, Table};
use crate::model::{Kind, SourceStatus};
use crate::repository;
use crate::source::{CoinMarketCap, PriceSource};

/// The sources this service can ask.
pub struct Sources {
    coinmarketcap: CoinMarketCap,
    bcp: Bcp,
    cbr: Cbr,
}

impl Sources {
    /// The real sources, with keys from the environment.
    #[must_use]
    pub fn from_env() -> Self {
        Self::new(CoinMarketCap::from_env(), Bcp::new(), Cbr::new())
    }

    /// A set of sources built elsewhere - pointed at recordings, in tests.
    #[must_use]
    pub fn new(coinmarketcap: CoinMarketCap, bcp: Bcp, cbr: Cbr) -> Self {
        Self { coinmarketcap, bcp, cbr }
    }

    /// The `CoinMarketCap` source, for importing its catalogue.
    #[must_use]
    pub fn coinmarketcap(&self) -> &CoinMarketCap {
        &self.coinmarketcap
    }

    /// Names every source this service asks, switched on or not: the names
    /// nothing else may record a price under.
    #[must_use]
    pub fn names(&self) -> [&'static str; 3] {
        [self.coinmarketcap.name(), self.bcp.name(), self.cbr.name()]
    }

    /// Names the sources that are switched on.
    #[must_use]
    pub fn available(&self) -> Vec<&'static str> {
        let mut names = Vec::new();
        if self.coinmarketcap.is_available() {
            names.push(self.coinmarketcap.name());
        }
        // Central banks need no key, so they are always on.
        names.extend([self.bcp.name(), self.cbr.name()]);
        names
    }

    /// Every source, whether it is on, and how fresh what it last said is.
    ///
    /// # Errors
    ///
    /// Returns an error when the last observations cannot be read.
    pub async fn status(&self, pool: &PgPool) -> Result<Vec<SourceStatus>> {
        let now = Utc::now();
        let mut out = Vec::new();
        let cmc_off = (!self.coinmarketcap.is_available()).then(|| "AUSTERIS_CMC_API_KEY is not set".to_owned());
        for (name, prices, off_because) in [
            (self.coinmarketcap.name(), Kind::Crypto, cmc_off),
            (self.bcp.name(), Kind::Fx, None),
            (self.cbr.name(), Kind::Fx, None),
        ] {
            let last_observed_at = repository::last_observed(pool, name).await?;
            out.push(SourceStatus {
                name: name.to_owned(),
                prices,
                available: off_because.is_none(),
                off_because,
                last_observed_at,
                stale: last_observed_at.is_none_or(|last| prices.is_stale(last, now)),
            });
        }
        Ok(out)
    }
}

/// The ledger's contract, as the one place official rates are handed to.
#[derive(Clone)]
pub struct Ledger {
    client: LedgerServiceClient<Channel>,
}

impl Ledger {
    /// A client that connects on first use.
    ///
    /// Lazy, because the market may start before the ledger answers - in one
    /// process they come up side by side - and a refresh that finds it not yet
    /// there reports a failure and tries again next time, rather than the
    /// market refusing to start.
    ///
    /// # Errors
    ///
    /// Returns an error when the address is not one.
    pub fn connect_lazy(address: &str) -> Result<Self> {
        let channel = Endpoint::from_shared(address.to_owned())
            .with_context(|| format!("`{address}` is not the ledger's address"))?
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(30))
            .connect_lazy();
        Ok(Self {
            client: LedgerServiceClient::new(channel),
        })
    }

    /// Hands a table to the ledger; returns how many rates it did not have.
    async fn record(&self, source: &str, table: &Table) -> Result<u32> {
        let request = RecordRatesRequest {
            source: source.to_owned(),
            rates: table
                .rates
                .iter()
                .map(|(code, rate)| Rate {
                    base: code.clone(),
                    quote: table.home.to_owned(),
                    on_date: table.on_date.to_string(),
                    rate: rate.to_string(),
                })
                .collect(),
        };
        let response = self.client.clone().record_rates(request).await.context("handing rates to the ledger")?;
        Ok(response.into_inner().recorded)
    }

    /// Hands days crypto closed at to the ledger as those days' rates;
    /// returns how many it did not have.
    ///
    /// One request per source, in parts small enough for any message limit: a
    /// first hand-over carries every day the market has prices for.
    async fn record_closes(&self, closes: &[repository::Close]) -> Result<u32> {
        let mut sources: Vec<&str> = closes.iter().map(|close| close.source.as_str()).collect();
        sources.sort_unstable();
        sources.dedup();
        let mut recorded = 0;
        for source in sources {
            let rates: Vec<Rate> = closes
                .iter()
                .filter(|close| close.source == source)
                .map(|close| Rate {
                    base: close.symbol.to_ascii_uppercase(),
                    quote: close.quote_currency.clone(),
                    on_date: close.on_date.to_string(),
                    rate: close.price.normalize().to_string(),
                })
                .collect();
            for part in rates.chunks(CLOSES_PER_REQUEST) {
                let request = RecordRatesRequest {
                    source: rate_source(source),
                    rates: part.to_vec(),
                };
                let response = self.client.clone().record_rates(request).await.context("handing closes to the ledger")?;
                recorded += response.into_inner().recorded;
            }
        }
        Ok(recorded)
    }
}

/// How many rates go in one request to the ledger.
const CLOSES_PER_REQUEST: usize = 1000;

/// How many ended days each refresh hands on again.
///
/// A week: a price said by hand for last Tuesday reaches the ledger with the
/// next refresh, and a market that was down for a few days catches up. Handing
/// on a day the ledger already has costs nothing - it keeps the first rate it
/// was given. Further back is handed on once, when the service starts.
pub const CLOSES_AGAIN_DAYS: u64 = 7;

/// The name a close is recorded under in the ledger.
///
/// A source's own name, except a price someone said by hand: in the ledger
/// `manual` is a rate a person typed there, kept by other rules, and a module
/// may not record under it.
fn rate_source(source: &str) -> String {
    if source.eq_ignore_ascii_case("manual") {
        "manual-price".to_owned()
    } else {
        source.to_owned()
    }
}

/// Whether a ticker is also a currency code the ledger keeps money in: three
/// to five letters, as `BTC`, `USDT` and `FDUSD` are and `1INCH` is not.
fn is_currency(symbol: &str) -> bool {
    (3..=5).contains(&symbol.len()) && symbol.chars().all(|c| c.is_ascii_alphabetic())
}

/// Hands every day crypto closed at since `from` - every day there are prices
/// for, when `None` - to the ledger; returns how many rates it did not have.
///
/// # Errors
///
/// Returns an error when the closes cannot be read here, or the ledger does
/// not take them.
pub async fn hand_on_closes(pool: &PgPool, ledger: &Ledger, from: Option<NaiveDate>) -> Result<u32> {
    let today = Utc::now().date_naive();
    let closes: Vec<repository::Close> = repository::crypto_closes(pool, from, today)
        .await?
        .into_iter()
        .filter(|close| is_currency(&close.symbol) && !close.symbol.eq_ignore_ascii_case(&close.quote_currency))
        .filter(|close| close.price > rust_decimal::Decimal::ZERO)
        .collect();
    if closes.is_empty() {
        return Ok(0);
    }
    ledger.record_closes(&closes).await
}

/// A source that was asked and did not answer.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct Failure {
    /// Which source - or `ledger`, when the rates were recorded here but could
    /// not be handed on.
    pub source: String,
    /// What went wrong, as the source or the network said it.
    pub error: String,
}

/// What a refresh did.
#[derive(Debug, Clone, Default, Serialize, utoipa::ToSchema)]
pub struct Refreshed {
    /// How many prices were recorded.
    pub recorded: usize,
    /// Which sources answered.
    pub sources: Vec<String>,
    /// Sources that were asked and failed - a partial refresh reports rather
    /// than pretends.
    pub failed: Vec<Failure>,
    /// Sources that cannot answer for a past day, when one was asked for.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<String>,
    /// How many official rates the ledger did not have until now.
    pub rates_handed_on: u32,
    /// How many days crypto closed at the ledger did not have until now, of
    /// the last [`CLOSES_AGAIN_DAYS`].
    pub closes_handed_on: u32,
}

impl Refreshed {
    fn failed(&mut self, source: &str, error: &anyhow::Error) {
        tracing::error!(source, error = format!("{error:#}"), "a price source failed");
        self.failed.push(Failure {
            source: source.to_owned(),
            error: format!("{error:#}"),
        });
    }
}

/// Asks every source that is on, records what they said, and hands official
/// rates to the ledger.
///
/// `on` asks for a past day; only sources that keep history can answer, and
/// the others are named in [`Refreshed::skipped`].
///
/// # Errors
///
/// Returns an error when a write to this service's own schema fails. A source
/// or the ledger failing is not an error of the refresh - it is reported in it.
pub async fn run(pool: &PgPool, sources: &Sources, ledger: Option<&Ledger>, on: Option<NaiveDate>) -> Result<Refreshed> {
    let mut refreshed = Refreshed::default();

    let cmc = &sources.coinmarketcap;
    if cmc.is_available() {
        if on.is_some() {
            refreshed.skipped.push(cmc.name().to_owned());
        } else {
            match crypto(pool, cmc).await {
                Ok(Some(recorded)) => {
                    refreshed.recorded += recorded;
                    refreshed.sources.push(cmc.name().to_owned());
                }
                Ok(None) => {}
                Err(error) => refreshed.failed(cmc.name(), &error),
            }
        }
    }

    // Today, as the server reckons it, when no day was asked for: a bank asked
    // for "today" in its own timezone's late evening answers with the table in
    // force on that day, which is the one wanted.
    let day = on.unwrap_or_else(|| Utc::now().date_naive());
    for (name, table) in [
        (sources.bcp.name(), sources.bcp.table(day).await),
        (sources.cbr.name(), sources.cbr.table(day).await),
    ] {
        let table = match table {
            Ok(table) => table,
            Err(error) => {
                refreshed.failed(name, &error);
                continue;
            }
        };

        refreshed.recorded += record_table(pool, name, &table).await?;
        refreshed.sources.push(name.to_owned());

        if let Some(ledger) = ledger {
            match ledger.record(name, &table).await {
                Ok(recorded) => refreshed.rates_handed_on += recorded,
                Err(error) => refreshed.failed("ledger", &error),
            }
        }
    }

    if let Some(ledger) = ledger {
        let from = Utc::now().date_naive() - Days::new(CLOSES_AGAIN_DAYS);
        match hand_on_closes(pool, ledger, Some(from)).await {
            Ok(recorded) => refreshed.closes_handed_on = recorded,
            Err(error) => refreshed.failed("ledger", &error),
        }
    }

    Ok(refreshed)
}

/// Prices every instrument bound to a crypto source. `None` when nothing is
/// bound to it, so there was nothing to ask.
async fn crypto(pool: &PgPool, source: &CoinMarketCap) -> Result<Option<usize>> {
    let bindings = repository::bindings_for(pool, source.name()).await?;
    if bindings.is_empty() {
        return Ok(None);
    }

    let external_ids: Vec<String> = bindings.iter().map(|b| b.external_id.clone()).collect();
    let quotes = source.quotes(&external_ids).await?;

    let mut recorded = 0;
    for quote in quotes {
        let Some(binding) = bindings.iter().find(|b| b.external_id == quote.external_id) else {
            // The source answered about something nobody asked for. Not an
            // error, but not ours to store either.
            continue;
        };
        repository::record_price(
            pool,
            binding.instrument_id,
            &quote.quote_currency,
            quote.observed_at,
            quote.price,
            source.name(),
        )
        .await?;
        recorded += 1;
    }
    Ok(Some(recorded))
}

/// Records a bank's table as prices of currency instruments.
///
/// A currency the bank publishes becomes an instrument the first time it is
/// seen, so a new account in a currency nobody held before has its rates
/// without anyone importing a catalogue. The observation is the start of the
/// day the table is in force for: a daily rate is a fact about a day, and
/// "as of" lookups then find it for any moment of that day.
async fn record_table(pool: &PgPool, source: &str, table: &Table) -> Result<usize> {
    let bound = repository::bindings_for(pool, source).await?;
    let observed_at = table.on_date.and_time(NaiveTime::MIN).and_utc();

    for (code, rate) in &table.rates {
        let instrument_id = if let Some(binding) = bound.iter().find(|binding| binding.external_id == *code) {
            binding.instrument_id
        } else {
            // Named by its code: the banks' own names are in Spanish and
            // Russian, and an instrument's name is shown to people who read
            // neither.
            let instrument = repository::upsert_instrument(pool, Kind::Fx, code, code, None).await?;
            repository::bind_source(pool, instrument.id, source, code, 100).await?;
            instrument.id
        };
        repository::record_price(pool, instrument_id, table.home, observed_at, *rate, source).await?;
    }
    Ok(table.rates.len())
}

/// How often the service refreshes on its own.
///
/// Hourly: the central banks publish once a day at an hour that differs by
/// country, and a crypto price older than two hours is already stale. At one
/// `CoinMarketCap` call per hundred instruments this stays well inside the
/// free plan's monthly credits.
pub const EVERY: Duration = Duration::from_hours(1);

/// Refreshes once shortly after start, then every [`EVERY`], forever.
///
/// Rates that nobody has to remember to fetch are the whole point: a screen
/// suggesting today's rate cannot rely on someone having called an endpoint
/// this morning.
pub async fn every_hour(pool: PgPool, sources: std::sync::Arc<Sources>, ledger: Option<Ledger>) {
    // Long enough for a process running every service to have its listeners
    // up, so the first hand-over to the ledger is not a failure by timing.
    tokio::time::sleep(Duration::from_secs(10)).await;
    // Every day there are prices for, once per start: the ledger may be new,
    // or older than the days the market has been collecting.
    if let Some(ledger) = &ledger {
        match hand_on_closes(&pool, ledger, None).await {
            Ok(recorded) => tracing::info!(recorded, "crypto closes handed to the ledger"),
            Err(error) => tracing::error!(error = format!("{error:#}"), "handing crypto closes to the ledger failed"),
        }
    }
    let mut ticks = tokio::time::interval(EVERY);
    loop {
        ticks.tick().await;
        match run(&pool, &sources, ledger.as_ref(), None).await {
            Ok(refreshed) => tracing::info!(
                recorded = refreshed.recorded,
                sources = refreshed.sources.join(", "),
                failed = refreshed.failed.len(),
                rates_handed_on = refreshed.rates_handed_on,
                closes_handed_on = refreshed.closes_handed_on,
                "prices refreshed"
            ),
            Err(error) => tracing::error!(error = format!("{error:#}"), "refreshing prices failed"),
        }
    }
}
