//! What the dashboard reads from the ledger, against a real PostgreSQL: money
//! in one currency at the rate of each line's day, months of money coming and
//! going, and the order a person keeps their accounts in.
//!
//! Without `AUSTERIS_DATABASE_URL` these skip themselves, and the CI job that
//! owns them fails when they do.

use std::str::FromStr;
use std::time::Duration;

use austeris_common::{Actor, Config, USER_HEADER, db};
use austeris_ledger::model::{AccountKind, Flow};
use austeris_ledger::repository::{self, NewEntry, NewLine, RateBook, Side};
use austeris_ledger::{MIGRATOR, routes};
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use chrono::NaiveDate;
use http_body_util::BodyExt;
use rust_decimal::Decimal;
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

/// The marker the CI job greps for; changing it means changing that job too.
const SKIP: &str = "skipped: AUSTERIS_DATABASE_URL is not set";

/// Opens a pool on a schema of this test's own, migrated from empty.
async fn pool(schema: &str) -> Option<PgPool> {
    let Ok(database_url) = std::env::var("AUSTERIS_DATABASE_URL") else {
        eprintln!("{SKIP}");
        return None;
    };
    let config = Config {
        database_url: Some(database_url),
        bind: String::new(),
        max_connections: 4,
        acquire_timeout: Duration::from_secs(10),
    };
    let pool = db::connect(&config, schema).await.expect("connecting to the test database");
    sqlx::query(sqlx::AssertSqlSafe(format!("DROP SCHEMA \"{schema}\" CASCADE")))
        .execute(&pool)
        .await
        .expect("dropping the test schema");
    pool.close().await;
    let pool = db::connect(&config, schema).await.expect("recreating the test schema");
    austeris_common::migrate::run(&pool, &MIGRATOR).await.expect("migrating");
    Some(pool)
}

fn decimal(digits: &str) -> Decimal {
    Decimal::from_str(digits).expect("a decimal")
}

fn day(year: i32, month: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(year, month, day).expect("a date")
}

/// Calls the service as the gateway would, on behalf of a person.
async fn call(pool: &PgPool, owner: Uuid, method: &str, uri: &str, body: Option<&str>) -> (StatusCode, serde_json::Value) {
    let request = Request::builder().method(method).uri(uri).header(USER_HEADER, owner.to_string());
    let request = match body {
        Some(json) => request.header(header::CONTENT_TYPE, "application/json").body(Body::from(json.to_owned())),
        None => request.body(Body::empty()),
    }
    .unwrap();
    let response = routes::router(pool.clone()).oneshot(request).await.unwrap();
    let status = response.status();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let text = String::from_utf8(body.to_vec()).unwrap();
    (status, serde_json::from_str(&text).unwrap_or(serde_json::Value::String(text)))
}

/// Money leaving `account` for `category`, or arriving from it when the
/// amount is negative.
async fn spend(pool: &PgPool, owner: Uuid, account: Uuid, category: Uuid, amount: &str, currency: &str, on: NaiveDate) {
    let amount = decimal(amount);
    repository::post_entry(
        pool,
        owner,
        &Actor::Person(owner),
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

fn amount(value: &serde_json::Value) -> Decimal {
    decimal(value.as_str().unwrap_or_else(|| panic!("{value} is not an amount")))
}

#[tokio::test]
async fn money_in_one_currency_is_each_line_at_the_rate_of_its_own_day() {
    let Some(pool) = pool("test_ledger_converted_totals").await else { return };
    let owner = Uuid::new_v4();
    let pyg = repository::create_account(&pool, owner, AccountKind::Cash, "Wallet", "PYG", Decimal::ZERO)
        .await
        .unwrap();
    let usd = repository::create_account(&pool, owner, AccountKind::Bank, "Dollars", "USD", Decimal::ZERO)
        .await
        .unwrap();
    let btc = repository::create_account(&pool, owner, AccountKind::CryptoWallet, "Cold", "BTC", Decimal::ZERO)
        .await
        .unwrap();
    let food = repository::create_category(&pool, owner, None, Flow::Expense, "Food").await.unwrap();
    let salary = repository::create_category(&pool, owner, None, Flow::Income, "Salary").await.unwrap();

    // A dollar bought 5000 guaranies in September and 8000 in October.
    repository::record_rate(&pool, "USD", "PYG", day(2026, 9, 1), decimal("5000"), "bcp")
        .await
        .unwrap();
    repository::record_rate(&pool, "USD", "PYG", day(2026, 10, 1), decimal("8000"), "bcp")
        .await
        .unwrap();
    spend(&pool, owner, pyg.id, food.id, "50000", "PYG", day(2026, 9, 15)).await;
    spend(&pool, owner, pyg.id, food.id, "80000", "PYG", day(2026, 10, 15)).await;
    spend(&pool, owner, usd.id, food.id, "5", "USD", day(2026, 10, 16)).await;
    spend(&pool, owner, usd.id, salary.id, "-1000", "USD", day(2026, 10, 31)).await;
    // No rate for BTC on any day: named, not counted as nothing.
    spend(&pool, owner, btc.id, food.id, "0.001", "BTC", day(2026, 10, 20)).await;

    let (status, body) = call(&pool, owner, "GET", "/ledger/totals?by=category&currency=usd", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["currency"], "USD");
    let groups = body["groups"].as_array().expect("groups");
    let food = groups.iter().find(|group| group["name"] == "Food").expect("food");
    // 50000 at 5000 is 10 dollars; 80000 at 8000 is 10 more - not 130000 at
    // October's rate, which would be 16.25.
    assert_eq!(amount(&food["converted"]["spent"]), decimal("25"), "{food}");
    assert_eq!(food["converted"]["unconverted"], serde_json::json!(["BTC"]));
    assert_eq!(
        food["amounts"].as_array().expect("amounts").len(),
        3,
        "the amounts in each currency are still there: {food}"
    );
    let salary = groups.iter().find(|group| group["name"] == "Salary").expect("salary");
    assert_eq!(amount(&salary["converted"]["earned"]), decimal("1000"));

    // Without a currency, nothing is converted.
    let (_, body) = call(&pool, owner, "GET", "/ledger/totals?by=category", None).await;
    assert!(body["groups"][0].get("converted").is_none(), "{body}");
    let (status, body) = call(&pool, owner, "GET", "/ledger/totals?by=category&currency=dollars", None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "currency.not_a_code");

    // Months of money coming and going: every month of the window, the one
    // in which nothing moved included and empty.
    let (status, body) = call(&pool, owner, "GET", "/ledger/cashflow?from=2026-08-10&to=2026-10-31&currency=USD", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["from"], "2026-08-01");
    let months = body["months"].as_array().expect("months");
    let names: Vec<&str> = months.iter().map(|month| month["month"].as_str().unwrap()).collect();
    assert_eq!(names, ["2026-08", "2026-09", "2026-10"]);
    assert_eq!(months[0]["amounts"], serde_json::json!([]));
    assert_eq!(amount(&months[1]["converted"]["spent"]), decimal("10"));
    assert_eq!(amount(&months[2]["converted"]["spent"]), decimal("15"));
    assert_eq!(amount(&months[2]["converted"]["earned"]), decimal("1000"));
    // The months of a window add up to its totals.
    let spent: Decimal = months.iter().map(|month| amount(&month["converted"]["spent"])).sum();
    assert_eq!(spent, amount(&food["converted"]["spent"]));

    let (status, body) = call(&pool, owner, "GET", "/ledger/cashflow?from=2010-01-01&to=2026-10-31", None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "request.window_too_wide");
    let (status, body) = call(&pool, owner, "GET", "/ledger/cashflow?from=2026-10-01&to=2026-09-30", None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
}

#[tokio::test]
async fn a_book_of_rates_answers_every_day_as_the_rate_of_that_day_would() {
    let Some(pool) = pool("test_ledger_rate_book").await else { return };
    // Stated, inverted and crossed through the dollar, on days that leave
    // gaps a lookup has to reach back over.
    repository::record_rate(&pool, "USD", "PYG", day(2026, 9, 1), decimal("5900"), "bcp")
        .await
        .unwrap();
    repository::record_rate(&pool, "USD", "PYG", day(2026, 9, 10), decimal("6000"), "bcp")
        .await
        .unwrap();
    repository::record_rate(&pool, "USD", "RUB", day(2026, 9, 5), decimal("85"), "cbr")
        .await
        .unwrap();
    repository::record_rate(&pool, "PYG", "RUB", day(2026, 9, 12), decimal("0.0141"), "manual")
        .await
        .unwrap();
    repository::record_rate(&pool, "BTC", "USD", day(2026, 9, 8), decimal("60000"), "coinmarketcap")
        .await
        .unwrap();

    let currencies = ["PYG".to_owned(), "RUB".to_owned(), "BTC".to_owned()];
    for into in ["USD", "RUB", "PYG"] {
        let book = RateBook::load(&pool, &currencies, into, day(2026, 9, 3), day(2026, 9, 20)).await.unwrap();
        for on in (2..=20).map(|d| day(2026, 9, d)) {
            for base in &currencies {
                let single = repository::rate_in_force(&pool, base, into, on).await.unwrap();
                let booked = book.rate(base, into, on);
                assert_eq!(
                    booked.as_ref().map(|rate| (rate.rate, rate.on_date, rate.source.clone())),
                    single.as_ref().map(|rate| (rate.rate, rate.on_date, rate.source.clone())),
                    "{base}->{into} on {on}"
                );
            }
        }
    }
}

#[tokio::test]
async fn accounts_read_in_the_order_their_person_keeps_them() {
    let Some(pool) = pool("test_ledger_account_order").await else { return };
    let owner = Uuid::new_v4();
    let wallet = repository::create_account(&pool, owner, AccountKind::Cash, "Wallet", "PYG", Decimal::ZERO)
        .await
        .unwrap();
    let bank = repository::create_account(&pool, owner, AccountKind::Bank, "Bank", "PYG", Decimal::ZERO)
        .await
        .unwrap();
    let cold = repository::create_account(&pool, owner, AccountKind::CryptoWallet, "Cold", "BTC", Decimal::ZERO)
        .await
        .unwrap();
    let names = |accounts: &serde_json::Value| -> Vec<String> {
        accounts
            .as_array()
            .expect("accounts")
            .iter()
            .map(|account| account["name"].as_str().unwrap().to_owned())
            .collect()
    };

    // A new account goes last.
    let (_, listed) = call(&pool, owner, "GET", "/ledger/accounts", None).await;
    assert_eq!(names(&listed), ["Wallet", "Bank", "Cold"]);

    let order = serde_json::json!({ "ids": [cold.id, wallet.id, bank.id] }).to_string();
    let (status, body) = call(&pool, owner, "PUT", "/ledger/accounts/order", Some(&order)).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (_, listed) = call(&pool, owner, "GET", "/ledger/accounts", None).await;
    assert_eq!(names(&listed), ["Cold", "Wallet", "Bank"]);
    let (_, balances) = call(&pool, owner, "GET", "/ledger/balances", None).await;
    assert_eq!(
        names(&balances["accounts"]),
        ["Cold", "Wallet", "Bank"],
        "balances read in another order: {balances}"
    );

    // A closed account still has a place, and is listed after the open ones.
    repository::set_account_closed(&pool, owner, wallet.id, true).await.unwrap();
    let (_, listed) = call(&pool, owner, "GET", "/ledger/accounts", None).await;
    assert_eq!(names(&listed), ["Cold", "Bank", "Wallet"]);

    // An order that leaves an account out, names one twice or names someone
    // else's is refused whole.
    let someone = repository::create_account(&pool, Uuid::new_v4(), AccountKind::Cash, "Theirs", "PYG", Decimal::ZERO)
        .await
        .unwrap();
    for ids in [
        serde_json::json!([cold.id, wallet.id]),
        serde_json::json!([cold.id, wallet.id, bank.id, bank.id]),
        serde_json::json!([cold.id, wallet.id, someone.id]),
    ] {
        let order = serde_json::json!({ "ids": ids }).to_string();
        let (status, body) = call(&pool, owner, "PUT", "/ledger/accounts/order", Some(&order)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(body["code"], "account.order_incomplete");
    }
    let (_, listed) = call(&pool, owner, "GET", "/ledger/accounts", None).await;
    assert_eq!(names(&listed), ["Cold", "Bank", "Wallet"]);
}

#[tokio::test]
async fn accounts_from_before_the_order_keep_the_order_they_were_listed_in() {
    let Some(pool) = pool("test_ledger_account_order_migration").await else {
        return;
    };
    austeris_common::migrate::undo(&pool, &MIGRATOR, 20_261_120_100_003)
        .await
        .expect("rolling back to v0.17");
    let owner = Uuid::new_v4();
    for (kind, name) in [("crypto_wallet", "Cold"), ("cash", "wallet"), ("bank", "Bank"), ("cash", "Envelope")] {
        sqlx::query("INSERT INTO accounts (owner_id, kind, name, currency) VALUES ($1, $2::account_kind, $3, 'PYG')")
            .bind(owner)
            .bind(kind)
            .bind(name)
            .execute(&pool)
            .await
            .expect("an account of the old form");
    }
    austeris_common::migrate::run(&pool, &MIGRATOR).await.expect("migrating forward");

    let names: Vec<String> = repository::accounts(&pool, owner)
        .await
        .unwrap()
        .into_iter()
        .map(|account| account.name)
        .collect();
    // By kind, then by name in any case - the order v0.17 listed them in.
    assert_eq!(names, ["Envelope", "wallet", "Bank", "Cold"]);
    let added = repository::create_account(&pool, owner, AccountKind::Cash, "Spare", "PYG", Decimal::ZERO)
        .await
        .unwrap();
    let last = repository::accounts(&pool, owner).await.unwrap().pop().expect("an account");
    assert_eq!(last.id, added.id, "a new account did not go last");
}
