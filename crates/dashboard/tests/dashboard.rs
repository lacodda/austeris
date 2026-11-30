//! The dashboard against a real PostgreSQL and the ledger's, the market's and
//! the portfolio's own contracts in the same process.
//!
//! Four schemas per test, as an installation has. The ledger, the market and
//! the portfolio are called through their gRPC implementations without a
//! socket - their real answers - so what is checked here is that the money and
//! the positions add up to what a person has, once, in one currency.
//!
//! Without `AUSTERIS_DATABASE_URL` these skip themselves, and the CI job that
//! owns them fails when they do.

use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use austeris_common::{Actor, Config, USER_HEADER, db};
use austeris_dashboard::peers::{Local, Portfolio, Positions};
use austeris_dashboard::repository::{self, Person};
use austeris_dashboard::{MIGRATOR, routes, snapshot};
use austeris_ledger::model::{AccountKind, Flow};
use austeris_ledger::repository::{NewEntry, NewLine, Side};
use austeris_market::model::Kind;
use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use chrono::{Days, NaiveDate, Utc};
use http_body_util::BodyExt;
use rust_decimal::Decimal;
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::sync::Notify;
use tonic::Status;
use tower::ServiceExt;
use uuid::Uuid;

/// The marker the CI job greps for; changing it means changing that job too.
const SKIP: &str = "skipped: AUSTERIS_DATABASE_URL is not set";

/// Opens a pool on a schema of this test's own, migrated from empty.
async fn pool(schema: &str, migrator: &'static sqlx::migrate::Migrator) -> Option<PgPool> {
    let Ok(database_url) = std::env::var("AUSTERIS_DATABASE_URL") else {
        eprintln!("{SKIP}");
        return None;
    };
    let config = Config {
        database_url: Some(database_url),
        bind: String::new(),
        max_connections: 8,
        acquire_timeout: Duration::from_secs(10),
    };
    let pool = db::connect(&config, schema).await.expect("connecting to the test database");
    sqlx::query(sqlx::AssertSqlSafe(format!("DROP SCHEMA \"{schema}\" CASCADE")))
        .execute(&pool)
        .await
        .expect("dropping the test schema");
    pool.close().await;
    let pool = db::connect(&config, schema).await.expect("recreating the test schema");
    austeris_common::migrate::run(&pool, migrator).await.expect("migrating");
    Some(pool)
}

fn decimal(digits: &str) -> Decimal {
    Decimal::from_str(digits).expect("a decimal")
}

/// The decimal a JSON field carries as a string.
fn number(value: &Value) -> Decimal {
    decimal(value.as_str().unwrap_or_else(|| panic!("{value} is not a decimal string")))
}

type Ledger = Local<austeris_ledger::grpc::Service>;
type PortfolioBooks = austeris_portfolio::services::Local<austeris_ledger::grpc::Service>;
type PortfolioMarket = austeris_portfolio::services::Local<austeris_market::grpc::Service>;
type Holdings = Local<austeris_portfolio::grpc::Service<PortfolioBooks, PortfolioMarket>>;

/// An installation and a person in it.
struct World {
    ledger_pool: PgPool,
    market_pool: PgPool,
    portfolio_pool: PgPool,
    pool: PgPool,
    owner: Uuid,
    today: NaiveDate,
}

impl World {
    async fn new(name: &str) -> Option<Self> {
        Some(Self {
            ledger_pool: pool(&format!("test_{name}_ledger"), &austeris_ledger::MIGRATOR).await?,
            market_pool: pool(&format!("test_{name}_market"), &austeris_market::MIGRATOR).await?,
            portfolio_pool: pool(&format!("test_{name}_portfolio"), &austeris_portfolio::MIGRATOR).await?,
            pool: pool(&format!("test_{name}_dashboard"), &MIGRATOR).await?,
            owner: Uuid::new_v4(),
            today: Utc::now().date_naive(),
        })
    }

    fn ledger(&self) -> Ledger {
        Local(Arc::new(austeris_ledger::grpc::Service::in_process(self.ledger_pool.clone())))
    }

    fn portfolio_books(&self) -> PortfolioBooks {
        austeris_portfolio::services::Local(Arc::new(austeris_ledger::grpc::Service::in_process(self.ledger_pool.clone())))
    }

    fn portfolio_market(&self) -> PortfolioMarket {
        austeris_portfolio::services::Local(Arc::new(austeris_market::grpc::Service::in_process(self.market_pool.clone())))
    }

    fn holdings(&self) -> Holdings {
        Local(Arc::new(austeris_portfolio::grpc::Service::in_process(
            self.portfolio_pool.clone(),
            self.portfolio_books(),
            self.portfolio_market(),
        )))
    }

    fn app(&self) -> Router {
        routes::router(self.pool.clone(), self.ledger(), self.holdings(), Arc::new(Notify::new()))
    }

    async fn call(&self, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        call(self.app(), self.owner, method, uri, body).await
    }

    async fn account(&self, kind: AccountKind, name: &str, currency: &str, opening: &str) -> Uuid {
        austeris_ledger::repository::create_account(&self.ledger_pool, self.owner, kind, name, currency, decimal(opening))
            .await
            .expect("an account")
            .id
    }

    async fn rate(&self, base: &str, quote: &str, on: NaiveDate, rate: &str) {
        austeris_ledger::repository::record_rate(&self.ledger_pool, base, quote, on, decimal(rate), "test")
            .await
            .expect("a rate");
    }

    /// Money leaving `account` for a category on a day.
    async fn spend(&self, account: Uuid, category: Uuid, amount: &str, currency: &str, on: NaiveDate) {
        let amount = decimal(amount);
        austeris_ledger::repository::post_entry(
            &self.ledger_pool,
            self.owner,
            &Actor::Person(self.owner),
            &NewEntry {
                occurred_on: on,
                lines: vec![
                    NewLine {
                        side: Side::Account(account),
                        amount: -amount,
                        currency: currency.to_owned(),
                        note: String::new(),
                    },
                    NewLine {
                        side: Side::Category(category),
                        amount,
                        currency: currency.to_owned(),
                        note: String::new(),
                    },
                ],
                ..NewEntry::default()
            },
        )
        .await
        .expect("an entry");
    }

    async fn take(&self) {
        let person = repository::person(&self.pool, self.owner).await.unwrap().expect("a person");
        snapshot::take(&self.pool, &self.ledger(), &self.holdings(), &person, self.today)
            .await
            .expect("taking a history");
    }

    fn ago(&self, days: u64) -> NaiveDate {
        self.today - Days::new(days)
    }
}

/// Calls a router as the gateway would, and reads JSON back.
async fn call(app: Router, owner: Uuid, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header(USER_HEADER, owner.to_string())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.map(|value| value.to_string()).unwrap_or_default()))
        .expect("a request");
    let response = app.oneshot(request).await.expect("an answer");
    let status = response.status();
    let bytes = response.into_body().collect().await.expect("a body").to_bytes();
    let text = String::from_utf8(bytes.to_vec()).expect("text");
    (status, serde_json::from_str(&text).unwrap_or(Value::String(text)))
}

#[tokio::test]
async fn a_person_is_worth_their_money_and_their_positions_less_what_they_owe() {
    let Some(world) = World::new("dashboard_worth").await else { return };
    let wallet = world.account(AccountKind::Cash, "Wallet", "PYG", "590000").await;
    world.account(AccountKind::Bank, "Bank", "USD", "1000").await;
    world.account(AccountKind::Loan, "Mortgage", "USD", "-3000").await;
    let exchange = world.account(AccountKind::CryptoWallet, "Exchange", "USDT", "1000").await;
    // A coin no market prices: kept, named, not counted.
    let odd = world.account(AccountKind::CryptoWallet, "Odd", "XYZ", "5").await;
    world.rate("USD", "PYG", world.ago(1), "5900").await;
    world.rate("USDT", "USD", world.ago(1), "0.999").await;
    let btc = austeris_market::repository::upsert_instrument(&world.market_pool, Kind::Crypto, "BTC", "Bitcoin", Some(8))
        .await
        .unwrap()
        .id;
    austeris_market::repository::record_price(
        &world.market_pool,
        btc,
        "USD",
        Utc::now() - chrono::Duration::minutes(5),
        decimal("61000"),
        "test",
    )
    .await
    .unwrap();
    let trades = austeris_portfolio::routes::router(world.portfolio_pool.clone(), world.portfolio_books(), world.portfolio_market());
    let bought_at = (Utc::now() - chrono::Duration::hours(1)).to_rfc3339();
    let (status, body) = call(
        trades,
        world.owner,
        "POST",
        "/portfolio/trades",
        Some(
            json!({ "kind": "buy", "account_id": exchange, "instrument_id": btc, "quantity": "0.01", "price": "60000", "fee": "0", "occurred_at": bought_at }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    // Until they choose, the currency most of their accounts are in.
    let (_, reading) = world.call("GET", "/dashboard/currency", None).await;
    assert_eq!(reading, json!({ "currency": "USD", "chosen": false }));

    let (status, overview) = world.call("GET", "/dashboard", None).await;
    assert_eq!(status, StatusCode::OK, "{overview}");
    let worth = &overview["worth"];
    // 590000 PYG at 5900 is 100; the exchange's 400 USDT left at 0.999 is
    // 399.6, and its 0.01 BTC at 61000 is 610.
    assert_eq!(number(&worth["assets"]), decimal("2109.6"), "{worth}");
    assert_eq!(number(&worth["liabilities"]), decimal("3000"));
    assert_eq!(number(&worth["net"]), decimal("-890.4"));
    assert_eq!(worth["left_out"], json!(["XYZ"]));

    // Each kind where its first account stands; the money beside a position
    // counted once, as the account's.
    let kinds: Vec<&str> = overview["groups"]
        .as_array()
        .unwrap()
        .iter()
        .map(|group| group["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["cash", "bank", "loan", "crypto_wallet"]);
    let crypto = &overview["groups"][3];
    let on_exchange = crypto["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|account| account["account_id"] == exchange.to_string())
        .unwrap();
    assert_eq!(number(&on_exchange["positions"]), decimal("610"));
    assert_eq!(number(&on_exchange["value"]), decimal("1009.6"));
    let unpriced = crypto["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|account| account["account_id"] == odd.to_string())
        .unwrap();
    assert_eq!(number(&unpriced["value"]), decimal("0"));
    assert_eq!(unpriced["left_out"], json!(["XYZ"]));
    assert!(overview.get("since").is_none(), "a first visit has nothing to compare with: {overview}");

    // Read in guaranies once they choose it.
    let (status, chosen) = world.call("PUT", "/dashboard/currency", Some(json!({ "currency": "pyg" }))).await;
    assert_eq!(status, StatusCode::OK, "{chosen}");
    assert_eq!(chosen, json!({ "currency": "PYG", "chosen": true }));
    let (_, overview) = world.call("GET", "/dashboard", None).await;
    assert_eq!(overview["worth"]["currency"], "PYG");
    assert_eq!(overview["chosen"], true);
    assert_eq!(number(&overview["groups"][0]["value"]), decimal("590000"));
    let _ = wallet;
}

/// A portfolio that is down.
#[derive(Clone)]
struct Down;

impl Portfolio for Down {
    fn worth(&self, _owner: Uuid, _on: Option<NaiveDate>, _currency: &str) -> impl Future<Output = Result<Vec<Positions>, Status>> + Send {
        std::future::ready(Err(Status::unavailable("down for the test")))
    }
}

#[tokio::test]
async fn a_portfolio_that_does_not_answer_is_left_out_by_name() {
    let Some(world) = World::new("dashboard_down").await else { return };
    world.account(AccountKind::Cash, "Wallet", "USD", "100").await;
    let app = routes::router(world.pool.clone(), world.ledger(), Down, Arc::new(Notify::new()));
    let (status, overview) = call(app, world.owner, "GET", "/dashboard", None).await;
    assert_eq!(status, StatusCode::OK, "{overview}");
    assert_eq!(number(&overview["worth"]["net"]), decimal("100"));
    assert_eq!(overview["worth"]["left_out"], json!(["portfolio"]));
}

#[tokio::test]
async fn a_history_reaches_back_to_the_start_of_the_books_and_keeps_old_days_as_taken() {
    let Some(world) = World::new("dashboard_history").await else { return };
    let wallet = world.account(AccountKind::Cash, "Wallet", "USD", "1000").await;
    let food = austeris_ledger::repository::create_category(&world.ledger_pool, world.owner, None, Flow::Expense, "Food")
        .await
        .unwrap()
        .id;
    world.spend(wallet, food, "100", "USD", world.ago(12)).await;
    world.spend(wallet, food, "50", "USD", world.ago(3)).await;

    let (status, visited) = world.call("POST", "/dashboard/visits", None).await;
    assert_eq!(status, StatusCode::OK, "{visited}");
    assert_eq!(visited["previous"], Value::Null);
    world.take().await;

    let (_, history) = world.call("GET", "/dashboard/worth", None).await;
    let days = history["days"].as_array().expect("days");
    // From the first entry's day - not a year of opening balances before it.
    assert_eq!(days.len(), 13, "{history}");
    assert_eq!(days[0]["on"], world.ago(12).to_string());
    assert_eq!(number(&days[0]["net"]), decimal("900"));
    assert_eq!(number(&days[9]["net"]), decimal("850"));
    assert_eq!(number(&days[12]["net"]), decimal("850"));

    // Late entries: one within the week before today changes its day; one
    // older than that leaves the day as it was taken.
    world.spend(wallet, food, "10", "USD", world.ago(2)).await;
    world.spend(wallet, food, "7", "USD", world.ago(10)).await;
    world.take().await;
    let (_, history) = world.call("GET", "/dashboard/worth", None).await;
    let net_on = |days_ago: u64| {
        let on = world.ago(days_ago).to_string();
        number(&history["days"].as_array().unwrap().iter().find(|day| day["on"] == on).expect("the day")["net"])
    };
    assert_eq!(net_on(2), decimal("833"), "a day of the last week was not taken again");
    assert_eq!(net_on(10), decimal("900"), "a day older than a week was taken again");

    // Another currency: the history is forgotten and worked out again in it.
    world.rate("USD", "EUR", world.ago(30), "0.5").await;
    world.call("PUT", "/dashboard/currency", Some(json!({ "currency": "EUR" }))).await;
    let (_, history) = world.call("GET", "/dashboard/worth", None).await;
    assert_eq!(history["currency"], "EUR");
    assert_eq!(history["days"], json!([]), "a history in dollars was read as euros");
    world.take().await;
    let (_, history) = world.call("GET", "/dashboard/worth", None).await;
    assert_eq!(number(&history["days"][0]["net"]), decimal("450"), "{history}");
}

#[tokio::test]
async fn since_the_last_visit_and_free_money_until_payday() {
    let Some(world) = World::new("dashboard_payday").await else { return };
    world.account(AccountKind::Cash, "Wallet", "USD", "100").await;
    world.account(AccountKind::Bank, "Bank", "USD", "1000").await;
    // Money put away is not money to live on.
    world.account(AccountKind::Deposit, "Savings", "USD", "5000").await;
    world.account(AccountKind::Loan, "Mortgage", "USD", "-3000").await;
    world.rate("USD", "PYG", world.ago(1), "5900").await;

    world.call("POST", "/dashboard/visits", None).await;
    sqlx::query("INSERT INTO visits (owner_id, on_date) VALUES ($1, $2)")
        .bind(world.owner)
        .bind(world.ago(3))
        .execute(&world.pool)
        .await
        .unwrap();
    let (_, visited) = world.call("POST", "/dashboard/visits", None).await;
    assert_eq!(visited["previous"], world.ago(3).to_string());
    let (_, overview) = world.call("GET", "/dashboard", None).await;
    assert_eq!(overview["since"]["visit"], world.ago(3).to_string());
    assert_eq!(number(&overview["since"]["worth"]["net"]), decimal("3100"));
    assert!(overview.get("payday").is_none());

    // A bill needs a payday to come before.
    let bill = json!({ "name": "Rent", "amount": "100", "currency": "USD", "due_on": world.today.to_string() });
    let (status, refused) = world.call("POST", "/dashboard/payday/bills", Some(bill.clone())).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["code"], "payday.not_set");

    let payday = world.today + Days::new(5);
    let (status, body) = world
        .call("PUT", "/dashboard/payday", Some(json!({ "on": payday, "amount": "1500", "currency": "usd" })))
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    for (bill, status) in [
        (bill, StatusCode::CREATED),
        // 59000 guaranies at 5900 is 10 dollars.
        (
            json!({ "name": "Internet", "amount": "59000", "currency": "PYG", "due_on": world.today + Days::new(1) }),
            StatusCode::CREATED,
        ),
        // Due after payday: paid from the next pay, not this one.
        (
            json!({ "name": "Insurance", "amount": "50", "currency": "USD", "due_on": world.today + Days::new(10) }),
            StatusCode::CREATED,
        ),
        (
            json!({ "name": " ", "amount": "50", "currency": "USD", "due_on": world.today }),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({ "name": "Gift", "amount": "0", "currency": "USD", "due_on": world.today }),
            StatusCode::BAD_REQUEST,
        ),
    ] {
        let (answered, body) = world.call("POST", "/dashboard/payday/bills", Some(bill)).await;
        assert_eq!(answered, status, "{body}");
    }

    let (_, overview) = world.call("GET", "/dashboard", None).await;
    let payday = &overview["payday"];
    assert_eq!(payday["days"], 5);
    assert_eq!(number(&payday["amount"]), decimal("1500"));
    assert_eq!(number(&payday["available"]), decimal("1100"), "{payday}");
    assert_eq!(number(&payday["bills_total"]), decimal("110"));
    // What is available less the bills, over the days left.
    assert_eq!(number(&payday["per_day"]), decimal("198"));
    assert_eq!(payday["bills"].as_array().unwrap().len(), 3);

    let (status, refused) = world.call("PUT", "/dashboard/payday", Some(json!({ "on": world.ago(1) }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(refused["code"], "payday.passed");
    let (status, refused) = world.call("PUT", "/dashboard/payday", Some(json!({ "on": world.today, "amount": "10" }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(refused["code"], "payday.amount_without_currency");

    let id = payday["bills"][0]["id"].as_str().unwrap().to_owned();
    let (status, _) = world.call("DELETE", &format!("/dashboard/payday/bills/{id}"), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, refused) = world.call("DELETE", &format!("/dashboard/payday/bills/{id}"), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(refused["code"], "bill.not_found");

    let (status, _) = world.call("DELETE", "/dashboard/payday", None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = world.call("DELETE", "/dashboard/payday", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let left: Vec<Person> = repository::people(&world.pool).await.unwrap();
    assert_eq!(left.len(), 1);
}
