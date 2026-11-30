//! Instruments and prices against a real PostgreSQL.
//!
//! What matters here lives in the database: that a price survives storage with
//! every digit intact, that priority decides which source answers, and that "as
//! of" means the newest observation *before* an instant rather than the nearest
//! one. Without `AUSTERIS_DATABASE_URL` these skip themselves, and the CI job
//! that owns them fails when they do.

use std::str::FromStr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use austeris_common::{Config, db};
// The service is exercised through its own trait rather than over a socket:
// what is worth testing is the contract's answers, not tonic's transport.
use austeris_proto::market::v1::market_service_server::MarketService as _;

use austeris_market::fx::{Bcp, Cbr};
use austeris_market::model::Kind;
use austeris_market::refresh::{self, Ledger, Sources};
use austeris_market::source::CoinMarketCap;
use austeris_market::{MIGRATOR, repository, routes};
use austeris_proto::ledger::v1::ledger_service_server::{LedgerService, LedgerServiceServer};
use austeris_proto::ledger::v1::{GetBalancesRequest, GetBalancesResponse, PostEntryRequest, PostEntryResponse, RecordRatesRequest, RecordRatesResponse};
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use chrono::{TimeZone, Utc};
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

/// A decimal from its digits, which is the only way to write one exactly.
fn decimal(digits: &str) -> Decimal {
    Decimal::from_str(digits).expect("a decimal")
}

/// Calls the service and returns the status and body.
async fn call(pool: &PgPool, method: &str, uri: &str, body: Option<&str>) -> (StatusCode, String) {
    let request = Request::builder().method(method).uri(uri);
    let request = match body {
        Some(json) => request.header(header::CONTENT_TYPE, "application/json").body(Body::from(json.to_owned())),
        None => request.body(Body::empty()),
    }
    .unwrap();

    let response = routes::router(pool.clone(), offline(), None).oneshot(request).await.unwrap();
    let status = response.status();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8(body.to_vec()).unwrap())
}

#[tokio::test]
async fn a_price_survives_storage_with_every_digit() {
    let Some(pool) = pool("test_market_precision").await else { return };
    let btc = repository::upsert_instrument(&pool, Kind::Crypto, "BTC", "Bitcoin", Some(8)).await.unwrap();

    // Eighteen decimal places, which is what the column promises and what a
    // token with 18 decimals actually needs.
    let exact = decimal("61234.567890123456789012");
    let observed = Utc.with_ymd_and_hms(2026, 9, 1, 12, 0, 0).unwrap();
    repository::record_price(&pool, btc.id, "USD", observed, exact, "test").await.unwrap();

    let stored = repository::price_at(&pool, btc.id, "USD", observed).await.unwrap().expect("the price");
    // NUMERIC(38, 18) keeps eighteen places; the input carries a few more, so
    // what comes back is the rounded value - and that rounding is the column's
    // promise, not a float's silent drift.
    assert_eq!(stored.price, decimal("61234.567890123456789012").round_dp(18));
    assert_eq!(stored.price.to_string(), "61234.567890123456789012");
}

#[tokio::test]
async fn priority_decides_which_source_answers() {
    let Some(pool) = pool("test_market_priority").await else { return };
    let btc = repository::upsert_instrument(&pool, Kind::Crypto, "BTC", "Bitcoin", Some(8)).await.unwrap();

    repository::bind_source(&pool, btc.id, "preferred", "x", 10).await.unwrap();
    repository::bind_source(&pool, btc.id, "fallback", "y", 50).await.unwrap();

    let observed = Utc.with_ymd_and_hms(2026, 9, 1, 12, 0, 0).unwrap();
    repository::record_price(&pool, btc.id, "USD", observed, decimal("100"), "fallback")
        .await
        .unwrap();
    repository::record_price(&pool, btc.id, "USD", observed, decimal("200"), "preferred")
        .await
        .unwrap();

    let price = repository::price_at(&pool, btc.id, "USD", observed).await.unwrap().expect("a price");
    assert_eq!(price.source, "preferred", "the lower priority number must win");
    assert_eq!(price.price, decimal("200"));
}

#[tokio::test]
async fn a_newer_observation_beats_a_better_ranked_stale_one() {
    let Some(pool) = pool("test_market_recency").await else { return };
    let btc = repository::upsert_instrument(&pool, Kind::Crypto, "BTC", "Bitcoin", Some(8)).await.unwrap();

    repository::bind_source(&pool, btc.id, "preferred", "x", 10).await.unwrap();
    repository::bind_source(&pool, btc.id, "fallback", "y", 50).await.unwrap();

    let morning = Utc.with_ymd_and_hms(2026, 9, 1, 9, 0, 0).unwrap();
    let noon = Utc.with_ymd_and_hms(2026, 9, 1, 12, 0, 0).unwrap();
    repository::record_price(&pool, btc.id, "USD", morning, decimal("100"), "preferred")
        .await
        .unwrap();
    repository::record_price(&pool, btc.id, "USD", noon, decimal("200"), "fallback").await.unwrap();

    // This is the whole point of a fallback: the preferred source went quiet at
    // nine, and a three-hour-old price is worse than a current one from the
    // second-choice source.
    let price = repository::price_at(&pool, btc.id, "USD", noon).await.unwrap().expect("a price");
    assert_eq!(price.source, "fallback");
    assert_eq!(price.price, decimal("200"));
}

#[tokio::test]
async fn as_of_means_before_rather_than_nearest() {
    let Some(pool) = pool("test_market_as_of").await else { return };
    let btc = repository::upsert_instrument(&pool, Kind::Crypto, "BTC", "Bitcoin", Some(8)).await.unwrap();

    let morning = Utc.with_ymd_and_hms(2026, 9, 1, 9, 0, 0).unwrap();
    let evening = Utc.with_ymd_and_hms(2026, 9, 1, 21, 0, 0).unwrap();
    repository::record_price(&pool, btc.id, "USD", morning, decimal("100"), "test").await.unwrap();
    repository::record_price(&pool, btc.id, "USD", evening, decimal("300"), "test").await.unwrap();

    // Asked about noon: the evening price is nearer in time but had not been
    // observed yet. Valuing a trade with a price from after it is how a
    // portfolio ends up worth what it never was.
    let noon = Utc.with_ymd_and_hms(2026, 9, 1, 12, 0, 0).unwrap();
    let price = repository::price_at(&pool, btc.id, "USD", noon).await.unwrap().expect("a price");
    assert_eq!(price.price, decimal("100"));

    // And nothing at all before the first observation.
    let dawn = Utc.with_ymd_and_hms(2026, 9, 1, 5, 0, 0).unwrap();
    assert!(repository::price_at(&pool, btc.id, "USD", dawn).await.unwrap().is_none());
}

#[tokio::test]
async fn prices_are_kept_per_currency() {
    let Some(pool) = pool("test_market_currency").await else { return };
    let btc = repository::upsert_instrument(&pool, Kind::Crypto, "BTC", "Bitcoin", Some(8)).await.unwrap();

    let observed = Utc.with_ymd_and_hms(2026, 9, 1, 12, 0, 0).unwrap();
    repository::record_price(&pool, btc.id, "USD", observed, decimal("61000"), "test")
        .await
        .unwrap();
    repository::record_price(&pool, btc.id, "PYG", observed, decimal("445300000"), "test")
        .await
        .unwrap();

    let usd = repository::price_at(&pool, btc.id, "USD", observed).await.unwrap().expect("USD");
    let pyg = repository::price_at(&pool, btc.id, "PYG", observed).await.unwrap().expect("PYG");
    assert_eq!(usd.price, decimal("61000"));
    assert_eq!(pyg.price, decimal("445300000"), "a price in one currency must not answer for another");
}

#[tokio::test]
async fn a_batch_answers_for_each_instrument_and_omits_the_unpriced() {
    let Some(pool) = pool("test_market_batch").await else { return };
    let btc = repository::upsert_instrument(&pool, Kind::Crypto, "BTC", "Bitcoin", Some(8)).await.unwrap();
    let eth = repository::upsert_instrument(&pool, Kind::Crypto, "ETH", "Ethereum", Some(18)).await.unwrap();
    let unpriced = repository::upsert_instrument(&pool, Kind::Crypto, "XMR", "Monero", Some(12)).await.unwrap();

    let observed = Utc.with_ymd_and_hms(2026, 9, 1, 12, 0, 0).unwrap();
    repository::record_price(&pool, btc.id, "USD", observed, decimal("61000"), "test")
        .await
        .unwrap();
    repository::record_price(&pool, eth.id, "USD", observed, decimal("2456.78"), "test")
        .await
        .unwrap();

    let prices = repository::latest_prices(&pool, &[btc.id, eth.id, unpriced.id], "USD").await.unwrap();
    assert_eq!(prices.len(), 2, "the unpriced instrument is absent, not an error");
    assert!(prices.iter().any(|(p, _)| p.instrument_id == btc.id));
    assert!(prices.iter().any(|(p, _)| p.instrument_id == eth.id));
}

#[tokio::test]
async fn history_is_bounded_by_its_window_and_ordered_oldest_first() {
    let Some(pool) = pool("test_market_history").await else { return };
    let btc = repository::upsert_instrument(&pool, Kind::Crypto, "BTC", "Bitcoin", Some(8)).await.unwrap();

    for (hour, price) in [(9, "100"), (12, "200"), (15, "300"), (18, "400")] {
        let at = Utc.with_ymd_and_hms(2026, 9, 1, hour, 0, 0).unwrap();
        repository::record_price(&pool, btc.id, "USD", at, decimal(price), "test").await.unwrap();
    }

    let from = Utc.with_ymd_and_hms(2026, 9, 1, 10, 0, 0).unwrap();
    let to = Utc.with_ymd_and_hms(2026, 9, 1, 16, 0, 0).unwrap();
    let history = repository::price_history(&pool, btc.id, "USD", from, to).await.unwrap();

    assert_eq!(history.len(), 2, "only the observations inside the window");
    assert_eq!(history[0].price, decimal("200"), "oldest first");
    assert_eq!(history[1].price, decimal("300"));
}

#[tokio::test]
async fn an_instrument_is_created_once_however_often_it_is_synced() {
    let Some(pool) = pool("test_market_idempotent").await else { return };

    let first = repository::upsert_instrument(&pool, Kind::Crypto, "BTC", "Bitcoin", Some(8)).await.unwrap();
    let again = repository::upsert_instrument(&pool, Kind::Crypto, "btc", "Bitcoin (renamed)", Some(8))
        .await
        .unwrap();

    // Same id: everything that references an instrument keeps working, and the
    // symbol is matched without regard to case.
    assert_eq!(first.id, again.id);
    assert_eq!(again.name, "Bitcoin (renamed)", "a later sync updates what it knows");
    assert_eq!(repository::instruments(&pool).await.unwrap().len(), 1);
}

#[tokio::test]
async fn history_survives_a_source_being_unbound() {
    let Some(pool) = pool("test_market_unbound").await else { return };
    let btc = repository::upsert_instrument(&pool, Kind::Crypto, "BTC", "Bitcoin", Some(8)).await.unwrap();

    repository::bind_source(&pool, btc.id, "retired", "x", 10).await.unwrap();
    let observed = Utc.with_ymd_and_hms(2026, 9, 1, 12, 0, 0).unwrap();
    repository::record_price(&pool, btc.id, "USD", observed, decimal("100"), "retired")
        .await
        .unwrap();

    sqlx::query("DELETE FROM instrument_sources WHERE instrument_id = $1")
        .bind(btc.id)
        .execute(&pool)
        .await
        .unwrap();

    // Removing a binding says "stop asking this source", not "forget what it
    // told us". A portfolio valued last year must still be valuable today.
    let price = repository::price_at(&pool, btc.id, "USD", observed).await.unwrap();
    assert!(price.is_some(), "the history vanished with the binding");
}

#[tokio::test]
async fn the_rest_surface_creates_reads_and_prices_an_instrument() {
    let Some(pool) = pool("test_market_rest").await else { return };

    let (status, body) = call(
        &pool,
        "POST",
        "/market/instruments",
        Some(r#"{"kind":"crypto","symbol":"BTC","name":"Bitcoin","decimals":8}"#),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let created: serde_json::Value = serde_json::from_str(&body).unwrap();
    let id = created["id"].as_str().expect("an id").to_owned();

    let (status, body) = call(&pool, "GET", &format!("/market/instruments/{id}"), None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("Bitcoin"), "{body}");

    let observed = Utc.with_ymd_and_hms(2026, 9, 1, 12, 0, 0).unwrap();
    repository::record_price(&pool, id.parse().unwrap(), "USD", observed, decimal("61234.5"), "test")
        .await
        .unwrap();

    let (status, body) = call(&pool, "GET", "/market/prices", None).await;
    assert_eq!(status, StatusCode::OK);
    // A string in JSON, not a number: a JavaScript client parsing a number gets
    // an IEEE double and has lost the value before rendering it (ADR 0004).
    // The trailing zeros are the column's scale coming back with the value -
    // NUMERIC(38, 18) stores 61234.5 as eighteen decimal places, and reporting
    // the scale it was stored at is more honest than trimming it here.
    assert!(body.contains(r#""price":"61234.500000000000000000""#), "the price is not a JSON string: {body}");
    assert!(!body.contains(r#""price":61234"#), "the price must never be a JSON number: {body}");
}

#[tokio::test]
async fn syncing_is_matched_before_an_instrument_id() {
    let Some(pool) = pool("test_market_route_order").await else { return };

    // `/instruments/sync` and `/instruments/{id}` overlap; if the parameter
    // route wins, `sync` is read as an id and the endpoint is unreachable.
    // Without a key the source is off, so a 503 here proves the sync handler
    // was reached - a 400 or 404 would mean it was not.
    let (status, body) = call(&pool, "POST", "/market/instruments/sync", None).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert!(body.contains("AUSTERIS_CMC_API_KEY"), "{body}");
}

#[tokio::test]
async fn a_source_cannot_be_bound_to_an_instrument_that_does_not_exist() {
    let Some(pool) = pool("test_market_bind_missing").await else { return };

    let missing = Uuid::new_v4();
    let (status, _) = call(
        &pool,
        "POST",
        &format!("/market/instruments/{missing}/sources"),
        Some(r#"{"source":"coinmarketcap","external_id":"1"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "a foreign-key error would have been a 500");
}

#[tokio::test]
async fn a_backwards_window_is_refused_rather_than_answered_empty() {
    let Some(pool) = pool("test_market_bad_window").await else { return };
    let btc = repository::upsert_instrument(&pool, Kind::Crypto, "BTC", "Bitcoin", Some(8)).await.unwrap();

    let uri = format!("/market/prices/{}/history?from=2026-09-02T00:00:00Z&to=2026-09-01T00:00:00Z", btc.id);
    let (status, _) = call(&pool, "GET", &uri, None).await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "an empty list would look like `no prices` rather than `bad question`"
    );
}

#[tokio::test]
async fn readiness_reports_the_schema_version_this_build_expects() {
    let Some(pool) = pool("test_market_readyz").await else { return };

    let (status, body) = call(&pool, "GET", "/readyz", None).await;
    assert_eq!(status, StatusCode::OK);
    let newest = MIGRATOR.iter().map(|m| m.version).max().expect("the service ships migrations");
    assert!(body.contains(&newest.to_string()), "{body}");
}

#[tokio::test]
async fn the_grpc_contract_answers_with_the_same_rule_as_rest() {
    let Some(pool) = pool("test_market_grpc").await else { return };
    let btc = repository::upsert_instrument(&pool, Kind::Crypto, "BTC", "Bitcoin", Some(8)).await.unwrap();
    let eth = repository::upsert_instrument(&pool, Kind::Crypto, "ETH", "Ethereum", Some(18)).await.unwrap();

    let morning = Utc.with_ymd_and_hms(2026, 9, 1, 9, 0, 0).unwrap();
    let noon = Utc.with_ymd_and_hms(2026, 9, 1, 12, 0, 0).unwrap();
    repository::record_price(&pool, btc.id, "USD", morning, decimal("60000"), "test").await.unwrap();
    repository::record_price(&pool, btc.id, "USD", noon, decimal("61234.5"), "test").await.unwrap();

    let service = austeris_market::grpc::Service::in_process(pool.clone());

    let response = service
        .get_prices(tonic::Request::new(austeris_proto::market::v1::GetPricesRequest {
            instrument_ids: vec![btc.id.to_string(), eth.id.to_string()],
            quote_currency: "USD".to_owned(),
        }))
        .await
        .expect("asking for prices")
        .into_inner();

    assert_eq!(response.prices.len(), 1, "the unpriced instrument is absent, not an error");
    let price = &response.prices[0];
    // A string on the wire, because protobuf has no decimal type (ADR 0004).
    assert_eq!(price.price, "61234.500000000000000000");
    assert_eq!(price.observed_at_unix_seconds, noon.timestamp());

    // "As of" reaches back, exactly as the REST surface does.
    let response = service
        .get_price_at(tonic::Request::new(austeris_proto::market::v1::GetPriceAtRequest {
            instrument_id: btc.id.to_string(),
            quote_currency: "USD".to_owned(),
            at_unix_seconds: Utc.with_ymd_and_hms(2026, 9, 1, 10, 0, 0).unwrap().timestamp(),
        }))
        .await
        .expect("asking for a price")
        .into_inner();

    let price = response.price.expect("a price before ten in the morning");
    assert_eq!(price.price, "60000.000000000000000000", "the noon price had not happened yet");

    // What each instrument is; one nobody knows is left out.
    let response = service
        .get_instruments(tonic::Request::new(austeris_proto::market::v1::GetInstrumentsRequest {
            instrument_ids: vec![eth.id.to_string(), Uuid::new_v4().to_string()],
        }))
        .await
        .expect("asking what instruments are")
        .into_inner();
    assert_eq!(response.instruments.len(), 1);
    assert_eq!(response.instruments[0].symbol, "ETH");
    assert_eq!(response.instruments[0].kind, "crypto");
    assert_eq!(response.instruments[0].name, "Ethereum");
}

#[tokio::test]
async fn an_unparseable_id_is_the_callers_mistake_not_an_empty_answer() {
    let Some(pool) = pool("test_market_grpc_bad_id").await else { return };

    let service = austeris_market::grpc::Service::in_process(pool);

    let status = service
        .get_prices(tonic::Request::new(austeris_proto::market::v1::GetPricesRequest {
            instrument_ids: vec!["not-a-uuid".to_owned()],
            quote_currency: "USD".to_owned(),
        }))
        .await
        .expect_err("an unparseable id");

    assert_eq!(status.code(), tonic::Code::InvalidArgument);
    assert!(status.message().contains("not-a-uuid"), "{}", status.message());
}

/// Sources that can never reach the internet: the banks point at a port
/// nothing listens on, and `CoinMarketCap` has only the key the environment
/// gives it - none, as the suite runs.
fn offline() -> Arc<Sources> {
    Arc::new(Sources::new(
        CoinMarketCap::from_env(),
        Bcp::new().with_base_url("http://127.0.0.1:9"),
        Cbr::new().with_base_url("http://127.0.0.1:9"),
    ))
}

/// Serves each bank's recorded answer on a local port, or an error for a bank
/// that is down.
async fn banks(bcp_up: bool) -> String {
    let bcp = include_str!("../fixtures/bcp-2026-09-18.html");
    let cbr = include_bytes!("../fixtures/cbr-2026-09-19.xml").to_vec();
    let app = axum::Router::new()
        .route(
            "/webapps/web/cotizacion/monedas",
            axum::routing::post(move || async move { if bcp_up { Ok(bcp) } else { Err(StatusCode::SERVICE_UNAVAILABLE) } }),
        )
        .route("/scripts/XML_daily_eng.asp", axum::routing::get(move || async move { cbr }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await });
    format!("http://{address}")
}

/// A ledger that keeps what it is handed, in place of the real one: this test
/// is about what the market sends, and the ledger's own tests are about what
/// it does with it.
#[derive(Default, Clone)]
struct Heard(Arc<Mutex<Vec<RecordRatesRequest>>>);

#[tonic::async_trait]
impl LedgerService for Heard {
    async fn post_entry(&self, _: tonic::Request<PostEntryRequest>) -> Result<tonic::Response<PostEntryResponse>, tonic::Status> {
        Err(tonic::Status::unimplemented("not part of this test"))
    }

    async fn get_balances(&self, _: tonic::Request<GetBalancesRequest>) -> Result<tonic::Response<GetBalancesResponse>, tonic::Status> {
        Err(tonic::Status::unimplemented("not part of this test"))
    }

    async fn record_rates(&self, request: tonic::Request<RecordRatesRequest>) -> Result<tonic::Response<RecordRatesResponse>, tonic::Status> {
        let request = request.into_inner();
        let recorded = u32::try_from(request.rates.len()).unwrap();
        self.0.lock().unwrap().push(request);
        Ok(tonic::Response::new(RecordRatesResponse { recorded }))
    }

    async fn list_accounts(
        &self,
        _: tonic::Request<austeris_proto::ledger::v1::ListAccountsRequest>,
    ) -> Result<tonic::Response<austeris_proto::ledger::v1::ListAccountsResponse>, tonic::Status> {
        Err(tonic::Status::unimplemented("not part of this test"))
    }

    async fn find_counterparty(
        &self,
        _: tonic::Request<austeris_proto::ledger::v1::FindCounterpartyRequest>,
    ) -> Result<tonic::Response<austeris_proto::ledger::v1::FindCounterpartyResponse>, tonic::Status> {
        Err(tonic::Status::unimplemented("not part of this test"))
    }

    async fn rate_at(
        &self,
        _: tonic::Request<austeris_proto::ledger::v1::RateAtRequest>,
    ) -> Result<tonic::Response<austeris_proto::ledger::v1::RateAtResponse>, tonic::Status> {
        Err(tonic::Status::unimplemented("not part of this test"))
    }

    async fn restate_entry(
        &self,
        _: tonic::Request<austeris_proto::ledger::v1::RestateEntryRequest>,
    ) -> Result<tonic::Response<austeris_proto::ledger::v1::RestateEntryResponse>, tonic::Status> {
        Err(tonic::Status::unimplemented("not part of this test"))
    }

    async fn withdraw_entry(
        &self,
        _: tonic::Request<austeris_proto::ledger::v1::WithdrawEntryRequest>,
    ) -> Result<tonic::Response<austeris_proto::ledger::v1::WithdrawEntryResponse>, tonic::Status> {
        Err(tonic::Status::unimplemented("not part of this test"))
    }
}

/// Starts [`Heard`] on a local port and connects to it the way the market does.
async fn listening_ledger() -> (Ledger, Heard) {
    let heard = Heard::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tonic::transport::Server::builder()
        .add_service(LedgerServiceServer::new(heard.clone()))
        .serve_with_incoming(tonic::transport::server::TcpIncoming::from(listener));
    tokio::spawn(server);
    (Ledger::connect_lazy(&format!("http://{address}")).unwrap(), heard)
}

#[tokio::test]
async fn a_refresh_records_each_central_banks_table_and_hands_it_to_the_ledger() {
    let Some(pool) = pool("test_market_fx_refresh").await else { return };
    let url = banks(true).await;
    let sources = Sources::new(CoinMarketCap::from_env(), Bcp::new().with_base_url(&url), Cbr::new().with_base_url(&url));
    let (ledger, heard) = listening_ledger().await;

    let refreshed = refresh::run(&pool, &sources, Some(&ledger), None).await.expect("refreshing");
    assert!(refreshed.failed.is_empty(), "{:?}", refreshed.failed);
    assert_eq!(refreshed.sources, ["bcp", "cbr"]);
    assert_eq!(refreshed.recorded, 10);
    assert_eq!(refreshed.rates_handed_on, 10);

    // One dollar instrument, priced by both banks in their own currencies.
    let instruments = repository::instruments(&pool).await.unwrap();
    let usd = instruments.iter().find(|i| i.kind == Kind::Fx && i.symbol == "USD").expect("the dollar");
    let in_pyg = repository::latest_prices(&pool, &[usd.id], "PYG").await.unwrap();
    assert_eq!(in_pyg[0].0.price, decimal("5956.04"));
    assert_eq!(in_pyg[0].0.observed_at, Utc.with_ymd_and_hms(2026, 9, 18, 0, 0, 0).unwrap());
    let in_rub = repository::latest_prices(&pool, &[usd.id], "RUB").await.unwrap();
    assert_eq!(in_rub[0].0.price, decimal("84.1975"));

    // Handed on as the day's rates, in the bank's currency, for the day the
    // bank named rather than the day asked.
    let heard = heard.0.lock().unwrap().clone();
    let bcp = heard.iter().find(|request| request.source == "bcp").expect("the Paraguayan table");
    let dollar = bcp.rates.iter().find(|rate| rate.base == "USD").expect("the dollar");
    assert_eq!(
        (dollar.quote.as_str(), dollar.on_date.as_str(), dollar.rate.as_str()),
        ("PYG", "2026-09-18", "5956.04")
    );
    assert!(
        heard
            .iter()
            .any(|request| request.source == "cbr" && request.rates.iter().any(|r| r.quote == "RUB"))
    );

    // A second refresh finds the instruments the first one made.
    refresh::run(&pool, &sources, Some(&ledger), None).await.expect("refreshing again");
    assert_eq!(repository::instruments(&pool).await.unwrap().len(), instruments.len());
}

#[tokio::test]
async fn each_ended_day_a_coin_closed_at_is_handed_to_the_ledger_as_that_days_rate() {
    let Some(pool) = pool("test_market_crypto_closes").await else { return };
    let btc = repository::upsert_instrument(&pool, Kind::Crypto, "BTC", "Bitcoin", Some(8)).await.unwrap();
    let usdt = repository::upsert_instrument(&pool, Kind::Crypto, "USDT", "Tether", Some(6)).await.unwrap();
    // A ticker that is no currency code: nothing an account can be kept in.
    let inch = repository::upsert_instrument(&pool, Kind::Crypto, "1INCH", "1inch", Some(18)).await.unwrap();
    let today = Utc::now().date_naive();
    let at = |days_ago: u64, hour: u32| (today - chrono::Days::new(days_ago)).and_hms_opt(hour, 0, 0).unwrap().and_utc();
    for (instrument, when, price, source) in [
        (btc.id, at(2, 9), "60000", "coinmarketcap"),
        (btc.id, at(2, 23), "61000", "coinmarketcap"),
        (btc.id, at(1, 12), "62000", "coinmarketcap"),
        // Said by hand later the same day: the last word of the day is the close.
        (btc.id, at(1, 22), "62500", "manual"),
        (usdt.id, at(1, 10), "0.9998", "coinmarketcap"),
        (inch.id, at(1, 10), "0.31", "coinmarketcap"),
    ] {
        repository::record_price(&pool, instrument, "USD", when, decimal(price), source).await.unwrap();
    }
    // Today has not closed: its last price so far is no day's rate.
    repository::record_price(&pool, btc.id, "USD", Utc::now(), decimal("63000"), "coinmarketcap")
        .await
        .unwrap();
    let (ledger, heard) = listening_ledger().await;

    let handed = refresh::hand_on_closes(&pool, &ledger, None).await.expect("handing on");
    assert_eq!(handed, 3);
    let heard = heard.0.lock().unwrap().clone();
    let rates: Vec<(String, String, String, String, String)> = heard
        .iter()
        .flat_map(|request| {
            request.rates.iter().map(|rate| {
                (
                    request.source.clone(),
                    rate.base.clone(),
                    rate.quote.clone(),
                    rate.on_date.clone(),
                    rate.rate.clone(),
                )
            })
        })
        .collect();
    let day = |days_ago: u64| (today - chrono::Days::new(days_ago)).to_string();
    let expected = [
        ("coinmarketcap", "BTC", "USD", day(2), "61000"),
        ("coinmarketcap", "USDT", "USD", day(1), "0.9998"),
        // A price said by hand goes to the ledger under a name of its own:
        // there `manual` is what a person typed into the books.
        ("manual-price", "BTC", "USD", day(1), "62500"),
    ];
    for (source, base, quote, on, rate) in expected {
        assert!(
            rates
                .iter()
                .any(|r| (r.0.as_str(), r.1.as_str(), r.2.as_str(), r.3.as_str(), r.4.as_str()) == (source, base, quote, on.as_str(), rate)),
            "{source} {base}->{quote} on {on} at {rate} was not handed on: {rates:?}"
        );
    }
    assert!(rates.iter().all(|r| r.3 != today.to_string()), "today was handed on: {rates:?}");
    assert!(rates.iter().all(|r| r.1 != "1INCH"), "a ticker that is no currency was handed on: {rates:?}");

    // A window hands on only the days in it.
    let (ledger, heard) = listening_ledger().await;
    refresh::hand_on_closes(&pool, &ledger, Some(today - chrono::Days::new(1)))
        .await
        .expect("handing on");
    let heard = heard.0.lock().unwrap().clone();
    assert!(heard.iter().flat_map(|request| &request.rates).all(|rate| rate.on_date == day(1)), "{heard:?}");
}

#[tokio::test]
async fn a_bank_that_is_down_costs_its_own_rates_and_is_named() {
    let Some(pool) = pool("test_market_fx_down").await else { return };
    let url = banks(false).await;
    let sources = Sources::new(CoinMarketCap::from_env(), Bcp::new().with_base_url(&url), Cbr::new().with_base_url(&url));

    let refreshed = refresh::run(&pool, &sources, None, None).await.expect("refreshing");
    assert_eq!(refreshed.sources, ["cbr"]);
    assert_eq!(refreshed.failed.len(), 1);
    assert_eq!(refreshed.failed[0].source, "bcp");
    assert!(refreshed.failed[0].error.contains("503"), "{}", refreshed.failed[0].error);
}

#[tokio::test]
async fn a_ledger_that_cannot_be_reached_is_a_failure_of_the_hand_over_not_of_the_refresh() {
    let Some(pool) = pool("test_market_fx_no_ledger").await else { return };
    let url = banks(true).await;
    let sources = Sources::new(CoinMarketCap::from_env(), Bcp::new().with_base_url(&url), Cbr::new().with_base_url(&url));
    let nowhere = Ledger::connect_lazy("http://127.0.0.1:9").unwrap();

    let refreshed = refresh::run(&pool, &sources, Some(&nowhere), None).await.expect("refreshing");
    // Recorded here all the same, and the failure says where it happened.
    assert_eq!(refreshed.recorded, 10);
    assert!(refreshed.failed.iter().all(|failure| failure.source == "ledger"), "{:?}", refreshed.failed);
    assert_eq!(refreshed.failed.len(), 2);
}

#[tokio::test]
async fn an_old_price_is_answered_and_marked_stale() {
    let Some(pool) = pool("test_market_stale").await else { return };
    let btc = repository::upsert_instrument(&pool, Kind::Crypto, "BTC", "Bitcoin", Some(8)).await.unwrap();
    let usd = repository::upsert_instrument(&pool, Kind::Fx, "USD", "USD", None).await.unwrap();
    let now = Utc::now();
    repository::record_price(&pool, btc.id, "USD", now - chrono::Duration::minutes(30), decimal("61000"), "test")
        .await
        .unwrap();
    repository::record_price(&pool, usd.id, "PYG", now - chrono::Duration::days(9), decimal("5900"), "bcp")
        .await
        .unwrap();

    let (_, body) = call(&pool, "GET", &format!("/market/prices?instruments={}&currency=USD", btc.id), None).await;
    let fresh: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(fresh[0]["stale"], false, "{body}");

    let (_, body) = call(&pool, "GET", &format!("/market/prices?instruments={}&currency=PYG", usd.id), None).await;
    let old: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(old[0]["stale"], true, "{body}");
    // Still the number, flattened beside the flag rather than nested under it.
    assert_eq!(decimal(old[0]["price"].as_str().unwrap()), decimal("5900"));
}

#[tokio::test]
async fn each_source_says_whether_it_is_on_and_how_old_its_last_word_is() {
    let Some(pool) = pool("test_market_sources").await else { return };
    let usd = repository::upsert_instrument(&pool, Kind::Fx, "USD", "USD", None).await.unwrap();
    let friday = Utc.with_ymd_and_hms(2026, 9, 18, 0, 0, 0).unwrap();
    repository::record_price(&pool, usd.id, "PYG", friday, decimal("5956.04"), "bcp").await.unwrap();

    let (status, body) = call(&pool, "GET", "/market/sources", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let sources: serde_json::Value = serde_json::from_str(&body).unwrap();
    let named = |name: &str| sources.as_array().unwrap().iter().find(|s| s["name"] == name).cloned().unwrap();

    // Without the key the crypto source is off, and says what it is missing.
    if std::env::var("AUSTERIS_CMC_API_KEY").is_err() {
        let cmc = named("coinmarketcap");
        assert_eq!(cmc["available"], false);
        assert_eq!(cmc["off_because"], "AUSTERIS_CMC_API_KEY is not set");
        assert_eq!(cmc["stale"], true, "a source that never answered is not current");
    }

    let bcp = named("bcp");
    assert_eq!(bcp["available"], true);
    assert_eq!(bcp["last_observed_at"], "2026-09-18T00:00:00Z");
    assert_eq!(bcp["stale"], true, "a table from 2026-09-18 is not today's");
}

#[tokio::test]
async fn a_refresh_for_a_day_that_has_not_happened_is_refused() {
    let Some(pool) = pool("test_market_future").await else { return };
    let tomorrow = Utc::now().date_naive() + chrono::Days::new(1);
    let (status, body) = call(&pool, "POST", &format!("/market/prices/refresh?on={tomorrow}"), None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
}

#[tokio::test]
async fn a_price_said_by_hand_is_the_latest_and_goes_stale_like_any() {
    let Some(pool) = pool("test_market_manual").await else { return };
    let coin = repository::upsert_instrument(&pool, Kind::Crypto, "BTC", "Bitcoin", Some(8)).await.unwrap();
    let flat = repository::upsert_instrument(&pool, Kind::Manual, "FLAT", "The flat", None).await.unwrap();
    // A source's price, a day old.
    let yesterday = Utc::now() - chrono::Duration::days(1);
    repository::record_price(&pool, coin.id, "USD", yesterday, decimal("60000"), "coinmarketcap")
        .await
        .unwrap();

    let (status, body) = call(
        &pool,
        "POST",
        &format!("/market/instruments/{}/prices", coin.id),
        Some(r#"{"price":"61000.5","currency":"usd"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let said: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(said["source"], "manual");
    assert_eq!(said["quote_currency"], "USD");
    assert_eq!(decimal(said["price"].as_str().unwrap()), decimal("61000.5"), "the newer word is the latest");
    assert_eq!(said["stale"], false);

    // A coin priced by hand last week is as old as a source's would be.
    let last_week = (Utc::now() - chrono::Duration::days(7)).to_rfc3339();
    let (status, body) = call(
        &pool,
        "POST",
        &format!("/market/instruments/{}/prices", coin.id),
        Some(&format!(r#"{{"price":"55000","currency":"EUR","observed_at":"{last_week}"}}"#)),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert!(body.contains(r#""stale":true"#), "{body}");
    // Something priced by hand only stays current as long as its owner says.
    let (_, body) = call(
        &pool,
        "POST",
        &format!("/market/instruments/{}/prices", flat.id),
        Some(&format!(r#"{{"price":"95000","currency":"USD","observed_at":"{last_week}"}}"#)),
    )
    .await;
    assert!(body.contains(r#""stale":false"#), "{body}");

    for (wrong, why) in [
        (r#"{"price":"0","currency":"USD"}"#, "nothing"),
        (r#"{"price":"-5","currency":"USD"}"#, "a negative price"),
        (r#"{"price":"5","currency":"US"}"#, "a currency that is not a code"),
        (
            r#"{"price":"5","currency":"USD","observed_at":"2999-01-01T00:00:00Z"}"#,
            "a moment that has not happened",
        ),
    ] {
        let (status, body) = call(&pool, "POST", &format!("/market/instruments/{}/prices", coin.id), Some(wrong)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{why} was taken for a price: {body}");
    }
    let (status, _) = call(
        &pool,
        "POST",
        &format!("/market/instruments/{}/prices", Uuid::new_v4()),
        Some(r#"{"price":"5","currency":"USD"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_history_brought_from_elsewhere_is_recorded_whole_under_its_name() {
    let Some(pool) = pool("test_market_brought").await else { return };
    let btc = repository::upsert_instrument(&pool, Kind::Crypto, "BTC", "Bitcoin", Some(8)).await.unwrap();
    let eth = repository::upsert_instrument(&pool, Kind::Crypto, "ETH", "Ethereum", Some(18)).await.unwrap();
    let history = serde_json::json!({
        "source": "austeris-2025",
        "prices": [
            { "instrument_id": btc.id, "price": "84123.456789012345678", "currency": "usd", "observed_at": "2025-03-05T12:00:00Z" },
            { "instrument_id": btc.id, "price": "86000", "currency": "USD", "observed_at": "2025-03-06T12:00:00Z" },
            // The same moment twice in one call: the later word counts.
            { "instrument_id": btc.id, "price": "1", "currency": "USD", "observed_at": "2025-03-07T12:00:00Z" },
            { "instrument_id": btc.id, "price": "87000", "currency": "USD", "observed_at": "2025-03-07T12:00:00Z" },
            { "instrument_id": eth.id, "price": "2200.5", "currency": "USD", "observed_at": "2025-03-05T12:00:00Z" },
        ]
    });
    let (status, body) = call(&pool, "POST", "/market/prices", Some(&history.to_string())).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(serde_json::from_str::<serde_json::Value>(&body).unwrap()["recorded"], 4);

    // Every digit, under the name it was brought under, and found "as of" a
    // moment like any price.
    let then = Utc.with_ymd_and_hms(2025, 3, 5, 18, 0, 0).unwrap();
    let price = repository::price_at(&pool, btc.id, "USD", then).await.unwrap().expect("a price then");
    assert_eq!(price.price, decimal("84123.456789012345678"));
    assert_eq!(price.source, "austeris-2025");
    let later = Utc.with_ymd_and_hms(2025, 3, 8, 0, 0, 0).unwrap();
    assert_eq!(
        repository::price_at(&pool, btc.id, "USD", later).await.unwrap().expect("a price").price,
        decimal("87000")
    );

    // Brought again, corrected: the same observations, not a second set.
    let corrected = serde_json::json!({ "source": "austeris-2025", "prices": [
        { "instrument_id": btc.id, "price": "86500", "currency": "USD", "observed_at": "2025-03-06T12:00:00Z" },
    ]});
    let (status, _) = call(&pool, "POST", "/market/prices", Some(&corrected.to_string())).await;
    assert_eq!(status, StatusCode::CREATED);
    let window = repository::price_history(
        &pool,
        btc.id,
        "USD",
        Utc.with_ymd_and_hms(2025, 3, 1, 0, 0, 0).unwrap(),
        Utc.with_ymd_and_hms(2025, 3, 31, 0, 0, 0).unwrap(),
    )
    .await
    .unwrap();
    let prices: Vec<Decimal> = window.iter().map(|price| price.price.normalize()).collect();
    assert_eq!(prices, [decimal("84123.456789012345678"), decimal("86500"), decimal("87000")]);

    // All or nothing: one bad price, and none of the call is recorded.
    let one_bad = |source: &str, price: &str, currency: &str, at: &str, instrument: Uuid| {
        serde_json::json!({ "source": source, "prices": [
            { "instrument_id": eth.id, "price": "2300", "currency": "USD", "observed_at": "2025-04-01T12:00:00Z" },
            { "instrument_id": instrument, "price": price, "currency": currency, "observed_at": at },
        ]})
        .to_string()
    };
    for (body, why) in [
        (one_bad("austeris-2025", "0", "USD", "2025-04-02T00:00:00Z", btc.id), "a price of nothing"),
        (
            one_bad("austeris-2025", "5", "dollars", "2025-04-02T00:00:00Z", btc.id),
            "a currency that is not a code",
        ),
        (
            one_bad("austeris-2025", "5", "USD", "2999-01-01T00:00:00Z", btc.id),
            "a moment that has not happened",
        ),
        (
            one_bad("austeris-2025", "5", "USD", "2025-04-02T00:00:00Z", Uuid::new_v4()),
            "an instrument nobody knows",
        ),
        // A live source's history is only what it said.
        (one_bad("coinmarketcap", "5", "USD", "2025-04-02T00:00:00Z", btc.id), "a live source's name"),
        (one_bad("Old Tracker", "5", "USD", "2025-04-02T00:00:00Z", btc.id), "a name that is not one"),
        (r#"{"source":"austeris-2025","prices":[]}"#.to_owned(), "nothing at all"),
    ] {
        let (status, answer) = call(&pool, "POST", "/market/prices", Some(&body)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{why} was recorded: {answer}");
    }
    let april = repository::price_at(&pool, eth.id, "USD", Utc.with_ymd_and_hms(2025, 4, 30, 0, 0, 0).unwrap())
        .await
        .unwrap()
        .expect("March's price");
    assert_eq!(april.price, decimal("2200.5"), "part of a refused call was recorded");
}
