//! Reconciling an account with what its bank says, its balance day by day,
//! and the days nothing was recorded on - against a real PostgreSQL.
//!
//! Without `AUSTERIS_DATABASE_URL` these skip themselves, and the CI job that
//! owns them fails when they do.

use std::str::FromStr;
use std::time::Duration;

use austeris_common::{Actor, Config, USER_HEADER, db};
use austeris_ledger::model::{AccountKind, Flow};
use austeris_ledger::repository::{self, NewEntry, NewLine, Side};
use austeris_ledger::{MIGRATOR, routes};
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use chrono::{Days, NaiveDate, Utc};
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

fn today() -> NaiveDate {
    Utc::now().date_naive()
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

/// Money leaving `account` for `category` on a day, or arriving from it when
/// the amount is negative; held rather than posted when `pending`.
async fn spend(pool: &PgPool, owner: Uuid, account: Uuid, category: Uuid, amount: &str, on: NaiveDate, pending: bool) -> Uuid {
    let amount = decimal(amount);
    repository::post_entry(
        pool,
        owner,
        &Actor::Person(owner),
        &NewEntry {
            occurred_on: on,
            description: format!("spent {amount} on {on}"),
            pending,
            lines: vec![
                NewLine {
                    side: Side::Account(account),
                    amount: -amount,
                    currency: "EUR".to_owned(),
                    note: String::new(),
                },
                NewLine {
                    side: Side::Category(category),
                    amount,
                    currency: "EUR".to_owned(),
                    note: String::new(),
                },
            ],
            ..NewEntry::default()
        },
    )
    .await
    .expect("an entry")
    .entry
    .id
}

fn amount(value: &serde_json::Value) -> Decimal {
    decimal(value.as_str().unwrap_or_else(|| panic!("{value} is not an amount")))
}

/// The balance the accounts list shows for an account, with its mark.
async fn balance(pool: &PgPool, owner: Uuid, account: Uuid) -> serde_json::Value {
    let (status, body) = call(pool, owner, "GET", "/ledger/balances", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|each| each["account_id"] == account.to_string())
        .cloned()
        .expect("the account's balance")
}

#[tokio::test]
async fn a_balance_the_books_agree_with_posts_nothing_and_marks_the_account() {
    let Some(pool) = pool("test_ledger_reconcile_agrees").await else { return };
    let owner = Uuid::new_v4();
    let bank = repository::create_account(&pool, owner, AccountKind::Bank, "Bank", "EUR", decimal("100"))
        .await
        .unwrap();
    let food = repository::create_category(&pool, owner, None, Flow::Expense, "Food").await.unwrap();
    spend(&pool, owner, bank.id, food.id, "30", day(2026, 12, 1), false).await;

    assert!(balance(&pool, owner, bank.id).await.get("reconciled").is_none(), "nothing reconciled yet");

    let (status, body) = call(
        &pool,
        owner,
        "POST",
        &format!("/ledger/accounts/{}/reconciliations", bank.id),
        Some(r#"{"balance": "70.00", "on": "2026-12-02"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["on"], "2026-12-02");
    assert_eq!(amount(&body["difference"]), Decimal::ZERO);
    assert!(body.get("entry_id").is_none(), "nothing to post: {body}");

    let (_, entries) = call(&pool, owner, "GET", &format!("/ledger/entries?account={}", bank.id), None).await;
    assert_eq!(entries.as_array().unwrap().len(), 1, "only the spending: {entries}");

    let shown = balance(&pool, owner, bank.id).await;
    assert_eq!(shown["reconciled"]["on"], "2026-12-02");
    assert_eq!(amount(&shown["reconciled"]["off_by"]), Decimal::ZERO);
}

#[tokio::test]
async fn a_difference_is_posted_on_the_day_as_money_the_books_missed() {
    let Some(pool) = pool("test_ledger_reconcile_difference").await else { return };
    let owner = Uuid::new_v4();
    let wallet = repository::create_account(&pool, owner, AccountKind::Cash, "Wallet", "EUR", decimal("200"))
        .await
        .unwrap();
    let food = repository::create_category(&pool, owner, None, Flow::Expense, "Food").await.unwrap();
    spend(&pool, owner, wallet.id, food.id, "50", day(2026, 12, 1), false).await;

    // 150 by the books, 120 in the wallet: thirty went on something nobody
    // wrote down.
    let (status, body) = call(
        &pool,
        owner,
        "POST",
        &format!("/ledger/accounts/{}/reconciliations", wallet.id),
        Some(r#"{"balance": "120", "on": "2026-12-03"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(amount(&body["difference"]), decimal("-30"));
    let entry_id = body["entry_id"].as_str().expect("the difference was posted").to_owned();

    let (status, entry) = call(&pool, owner, "GET", &format!("/ledger/entries/{entry_id}"), None).await;
    assert_eq!(status, StatusCode::OK, "{entry}");
    assert_eq!(entry["occurred_on"], "2026-12-03");
    assert_eq!(entry["status"], "cleared");
    assert_eq!(entry["description"], "Reconciliation");

    // Filed under the ledger's own category, found by purpose.
    let (_, categories) = call(&pool, owner, "GET", "/ledger/categories", None).await;
    let unaccounted = categories
        .as_array()
        .unwrap()
        .iter()
        .find(|category| category["purpose"] == "unaccounted")
        .expect("the category for money the books missed");
    assert_eq!(unaccounted["name"], "Unaccounted");
    assert_eq!(unaccounted["flow"], "expense");

    // The books now say what the wallet holds, and the thirty count as spent.
    assert_eq!(amount(&balance(&pool, owner, wallet.id).await["amount"]), decimal("120"));
    let (_, totals) = call(&pool, owner, "GET", "/ledger/totals?by=category&from=2026-12-01&to=2026-12-31", None).await;
    let missed = totals["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|group| group["name"] == "Unaccounted")
        .expect("the money missed is in the totals");
    assert_eq!(amount(&missed["amounts"][0]["spent"]), decimal("30"));

    // Money found instead is less of it: twenty more than the books.
    let (status, body) = call(
        &pool,
        owner,
        "POST",
        &format!("/ledger/accounts/{}/reconciliations", wallet.id),
        Some(r#"{"balance": "140", "on": "2026-12-05"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(amount(&body["difference"]), decimal("20"));
    let (_, totals) = call(&pool, owner, "GET", "/ledger/totals?by=category&from=2026-12-01&to=2026-12-31", None).await;
    let missed = totals["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|group| group["name"] == "Unaccounted")
        .unwrap();
    assert_eq!(amount(&missed["amounts"][0]["spent"]), decimal("10"));

    // Remembered: it was the market. Filed there with the drafts' tool.
    let (status, body) = call(
        &pool,
        owner,
        "POST",
        "/ledger/entries/batch",
        Some(&format!(r#"{{"ids": ["{entry_id}"], "categorize": "{}"}}"#, food.id)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["changed"], serde_json::json!([entry_id]));
    let (_, entry) = call(&pool, owner, "GET", &format!("/ledger/entries/{entry_id}"), None).await;
    assert!(
        entry["lines"].as_array().unwrap().iter().any(|line| line["category_id"] == food.id.to_string()),
        "{entry}"
    );
}

#[tokio::test]
async fn the_mark_says_how_far_the_books_moved_on_or_before_its_day() {
    let Some(pool) = pool("test_ledger_reconcile_off_by").await else { return };
    let owner = Uuid::new_v4();
    let bank = repository::create_account(&pool, owner, AccountKind::Bank, "Bank", "EUR", decimal("100"))
        .await
        .unwrap();
    let food = repository::create_category(&pool, owner, None, Flow::Expense, "Food").await.unwrap();

    let (status, body) = call(
        &pool,
        owner,
        "POST",
        &format!("/ledger/accounts/{}/reconciliations", bank.id),
        Some(r#"{"balance": "100", "on": "2026-12-02"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    // After the day: the books still agree with what was read on it.
    spend(&pool, owner, bank.id, food.id, "15", day(2026, 12, 3), false).await;
    assert_eq!(amount(&balance(&pool, owner, bank.id).await["reconciled"]["off_by"]), Decimal::ZERO);

    // Held on the day and posted after it: not in the balance read either.
    spend(&pool, owner, bank.id, food.id, "5", day(2026, 12, 2), true).await;
    assert_eq!(amount(&balance(&pool, owner, bank.id).await["reconciled"]["off_by"]), Decimal::ZERO);

    // A receipt for the week before, recorded late: the books moved since.
    let late = spend(&pool, owner, bank.id, food.id, "7", day(2026, 11, 30), false).await;
    let shown = balance(&pool, owner, bank.id).await;
    assert_eq!(shown["reconciled"]["on"], "2026-12-02");
    assert_eq!(amount(&shown["reconciled"]["off_by"]), decimal("-7"));
    let (_, listed) = call(&pool, owner, "GET", &format!("/ledger/accounts/{}/reconciliations", bank.id), None).await;
    assert_eq!(amount(&listed[0]["off_by"]), decimal("-7"));

    // Deleted again, they agree again.
    repository::delete_entry(&pool, owner, &Actor::Person(owner), late).await.unwrap();
    assert_eq!(amount(&balance(&pool, owner, bank.id).await["reconciled"]["off_by"]), Decimal::ZERO);

    // As of a day before it, there was no reconciliation yet.
    let (_, earlier) = call(&pool, owner, "GET", "/ledger/balances?as_of=2026-12-01", None).await;
    assert!(earlier["accounts"][0].get("reconciled").is_none(), "{earlier}");
}

#[tokio::test]
async fn taking_a_reconciliation_back_takes_its_difference_with_it() {
    let Some(pool) = pool("test_ledger_reconcile_undo").await else { return };
    let owner = Uuid::new_v4();
    let bank = repository::create_account(&pool, owner, AccountKind::Bank, "Bank", "EUR", decimal("100"))
        .await
        .unwrap();

    // A zero too many.
    let (_, body) = call(
        &pool,
        owner,
        "POST",
        &format!("/ledger/accounts/{}/reconciliations", bank.id),
        Some(r#"{"balance": "1000", "on": "2026-12-02"}"#),
    )
    .await;
    let id = body["id"].as_str().unwrap().to_owned();
    let entry_id = body["entry_id"].as_str().unwrap().to_owned();
    assert_eq!(amount(&balance(&pool, owner, bank.id).await["amount"]), decimal("1000"));

    // Somebody else's is not theirs to take back.
    let (status, _) = call(&pool, Uuid::new_v4(), "DELETE", &format!("/ledger/reconciliations/{id}"), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, body) = call(&pool, owner, "DELETE", &format!("/ledger/reconciliations/{id}"), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let shown = balance(&pool, owner, bank.id).await;
    assert_eq!(amount(&shown["amount"]), decimal("100"));
    assert!(shown.get("reconciled").is_none(), "{shown}");

    // The difference is in the trash, where it can still come back from.
    let (_, trash) = call(&pool, owner, "GET", "/ledger/trash", None).await;
    assert!(
        trash["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|trashed| trashed["entry"]["id"] == entry_id.as_str()),
        "{trash}"
    );

    let (status, body) = call(&pool, owner, "DELETE", &format!("/ledger/reconciliations/{id}"), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["code"], "reconciliation.not_found");
}

#[tokio::test]
async fn what_cannot_be_reconciled_is_refused_with_a_reason() {
    let Some(pool) = pool("test_ledger_reconcile_refused").await else { return };
    let owner = Uuid::new_v4();
    let wallet = repository::create_account(&pool, owner, AccountKind::Cash, "Guaranies", "PYG", Decimal::ZERO)
        .await
        .unwrap();
    let path = format!("/ledger/accounts/{}/reconciliations", wallet.id);

    // A guarani has no cents.
    let (status, body) = call(&pool, owner, "POST", &path, Some(r#"{"balance": "1000.50"}"#)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "amount.too_precise");

    let later = today() + Days::new(3);
    let (status, body) = call(&pool, owner, "POST", &path, Some(&format!(r#"{{"balance": "1000", "on": "{later}"}}"#))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "reconciliation.future_day");

    // Another person's account is no account at all.
    let (status, body) = call(&pool, Uuid::new_v4(), "POST", &path, Some(r#"{"balance": "1000"}"#)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["code"], "account.not_found");
    let (status, _) = call(&pool, Uuid::new_v4(), "GET", &path, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    repository::set_account_closed(&pool, owner, wallet.id, true).await.unwrap();
    let (status, body) = call(&pool, owner, "POST", &path, Some(r#"{"balance": "1000"}"#)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "reconciliation.closed_account");
    assert_eq!(body["params"]["name"], "Guaranies");

    // The ledger's category name taken by money coming in: said, not posted
    // under the wrong flow.
    let other = Uuid::new_v4();
    let bank = repository::create_account(&pool, other, AccountKind::Bank, "Bank", "EUR", Decimal::ZERO)
        .await
        .unwrap();
    repository::create_category(&pool, other, None, Flow::Income, "Unaccounted").await.unwrap();
    let (status, body) = call(
        &pool,
        other,
        "POST",
        &format!("/ledger/accounts/{}/reconciliations", bank.id),
        Some(r#"{"balance": "5"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "category.unaccounted_blocked");
    let (_, listed) = call(&pool, other, "GET", &format!("/ledger/accounts/{}/reconciliations", bank.id), None).await;
    assert_eq!(listed, serde_json::json!([]), "nothing recorded when nothing could be posted");
}

#[tokio::test]
async fn an_accounts_balance_is_kept_day_by_day_from_when_its_books_begin() {
    let Some(pool) = pool("test_ledger_account_days").await else { return };
    let owner = Uuid::new_v4();
    let bank = repository::create_account(&pool, owner, AccountKind::Bank, "Bank", "EUR", decimal("100"))
        .await
        .unwrap();
    let food = repository::create_category(&pool, owner, None, Flow::Expense, "Food").await.unwrap();
    // Recorded today for days in the past: the books begin with the first.
    let first = today() - Days::new(10);
    spend(&pool, owner, bank.id, food.id, "10", first, false).await;
    spend(&pool, owner, bank.id, food.id, "5", first + Days::new(2), false).await;
    spend(&pool, owner, bank.id, food.id, "1", first + Days::new(2), false).await;
    // Held: not in the balance until it posts.
    spend(&pool, owner, bank.id, food.id, "50", first + Days::new(3), true).await;

    let from = first - Days::new(5);
    let to = first + Days::new(3);
    let (status, body) = call(&pool, owner, "GET", &format!("/ledger/accounts/{}/balances?from={from}&to={to}", bank.id), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["currency"], "EUR");
    assert_eq!(body["since"], first.to_string());
    let days: Vec<(String, Decimal)> = body["days"]
        .as_array()
        .unwrap()
        .iter()
        .map(|each| (each["on"].as_str().unwrap().to_owned(), amount(&each["balance"])))
        .collect();
    assert_eq!(
        days,
        vec![
            (first.to_string(), decimal("90")),
            ((first + Days::new(1)).to_string(), decimal("90")),
            ((first + Days::new(2)).to_string(), decimal("84")),
            ((first + Days::new(3)).to_string(), decimal("84")),
        ]
    );

    // A window starting inside the books carries what came before it.
    let from = first + Days::new(2);
    let (_, body) = call(
        &pool,
        owner,
        "GET",
        &format!("/ledger/accounts/{}/balances?from={from}&to={from}", bank.id),
        None,
    )
    .await;
    assert_eq!(amount(&body["days"][0]["balance"]), decimal("84"));

    // The last day is the balance the accounts list shows.
    let (_, body) = call(&pool, owner, "GET", &format!("/ledger/accounts/{}/balances", bank.id), None).await;
    let last = body["days"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(last["on"], today().to_string());
    assert_eq!(amount(&last["balance"]), amount(&balance(&pool, owner, bank.id).await["amount"]));

    let (status, body) = call(
        &pool,
        owner,
        "GET",
        &format!("/ledger/accounts/{}/balances?from=2026-12-02&to=2026-12-01", bank.id),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "request.backwards_window");
    let (status, body) = call(
        &pool,
        owner,
        "GET",
        &format!("/ledger/accounts/{}/balances?from=2010-01-01&to=2026-12-01", bank.id),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "request.window_too_wide");
    let (status, _) = call(&pool, Uuid::new_v4(), "GET", &format!("/ledger/accounts/{}/balances", bank.id), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_gap_is_a_day_with_nothing_recorded_since_the_books_began() {
    let Some(pool) = pool("test_ledger_gaps").await else { return };
    let owner = Uuid::new_v4();

    // No books, no gaps.
    let (status, body) = call(&pool, owner, "GET", "/ledger/gaps", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["days"], serde_json::json!([]));

    let bank = repository::create_account(&pool, owner, AccountKind::Bank, "Bank", "EUR", Decimal::ZERO)
        .await
        .unwrap();
    let food = repository::create_category(&pool, owner, None, Flow::Expense, "Food").await.unwrap();
    let first = today() - Days::new(20);
    spend(&pool, owner, bank.id, food.id, "1", first, false).await;
    spend(&pool, owner, bank.id, food.id, "1", first + Days::new(1), false).await;
    // Held still counts: it was recorded that day.
    spend(&pool, owner, bank.id, food.id, "1", first + Days::new(3), true).await;

    let from = first - Days::new(4);
    let to = first + Days::new(4);
    let (_, body) = call(&pool, owner, "GET", &format!("/ledger/gaps?from={from}&to={to}"), None).await;
    assert_eq!(body["from"], first.to_string(), "nothing before the books began is a gap");
    assert_eq!(body["to"], to.to_string());
    assert_eq!(
        body["days"],
        serde_json::json!([(first + Days::new(2)).to_string(), (first + Days::new(4)).to_string()])
    );

    // Somebody else's entries fill none of this person's days.
    let stranger = Uuid::new_v4();
    let theirs = repository::create_account(&pool, stranger, AccountKind::Bank, "Bank", "EUR", Decimal::ZERO)
        .await
        .unwrap();
    let their_food = repository::create_category(&pool, stranger, None, Flow::Expense, "Food").await.unwrap();
    spend(&pool, stranger, theirs.id, their_food.id, "1", first + Days::new(2), false).await;
    let (_, again) = call(&pool, owner, "GET", &format!("/ledger/gaps?from={from}&to={to}"), None).await;
    assert_eq!(again["days"], body["days"]);

    // By default, the week up to yesterday: today is not over.
    let (_, body) = call(&pool, owner, "GET", "/ledger/gaps", None).await;
    assert_eq!(body["to"], (today() - Days::new(1)).to_string());
    assert_eq!(body["from"], (today() - Days::new(7)).to_string());
    assert_eq!(body["days"].as_array().unwrap().len(), 7, "{body}");
}
