//! The dashboard's REST surface, behind the gateway at `/api/v1/dashboard`.

use std::sync::Arc;

use austeris_common::extract::{Json, Path, Query};
use austeris_common::{AppError, AppResult, Caller, Code, health};
use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{delete, get, post, put};
use chrono::{Days, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use tokio::sync::Notify;
use tonic::Status;
use uuid::Uuid;

use crate::model::{AccountGroup, AccountWorth, Bill, History, Overview, Payday, Since, Worth};
use crate::peers::{Ledger, Portfolio};
use crate::repository::{self, PaydayPlan};
use crate::snapshot::HISTORY_DAYS;
use crate::{MIGRATOR, worth};

/// What every handler reaches for.
pub struct Dashboard<L, P> {
    pool: PgPool,
    ledger: L,
    portfolio: P,
    wake: Arc<Notify>,
}

impl<L: Clone, P: Clone> Clone for Dashboard<L, P> {
    fn clone(&self) -> Self {
        Self {
            pool: self.pool.clone(),
            ledger: self.ledger.clone(),
            portfolio: self.portfolio.clone(),
            wake: Arc::clone(&self.wake),
        }
    }
}

/// Builds the service's router. `wake` is told when a history has to be
/// worked out now rather than on the hour.
pub fn router<L: Ledger + Clone + 'static, P: Portfolio + Clone + 'static>(pool: PgPool, ledger: L, portfolio: P, wake: Arc<Notify>) -> Router {
    Router::new()
        .merge(health::routes(Some(health::Readiness::new(pool.clone(), &MIGRATOR))))
        .route("/dashboard", get(overview::<L, P>))
        .route("/dashboard/worth", get(history::<L, P>))
        .route("/dashboard/currency", get(read_currency::<L, P>).put(choose_currency::<L, P>))
        .route("/dashboard/visits", post(visit::<L, P>))
        .route("/dashboard/payday", put(set_payday::<L, P>).delete(forget_payday::<L, P>))
        .route("/dashboard/payday/bills", post(add_bill::<L, P>))
        .route("/dashboard/payday/bills/{id}", delete(remove_bill::<L, P>))
        .with_state(Dashboard { pool, ledger, portfolio, wake })
}

/// Today, as the books reckon it.
fn today() -> NaiveDate {
    Utc::now().date_naive()
}

/// The ledger did not answer: there is no worth to speak of without it.
fn ledger_down(status: &Status) -> AppError {
    AppError::unavailable(
        Code::DashboardLedgerUnavailable,
        anyhow::anyhow!("the ledger is not answering: {}", status.message()),
    )
}

/// A currency code, normalised, or the refusal of one.
fn currency_code(raw: &str) -> AppResult<String> {
    austeris_ledger::currency::code(raw).ok_or_else(|| {
        AppError::bad_request(
            Code::CurrencyNotACode,
            anyhow::anyhow!("`{raw}` is not a currency code; three letters, as in USD or PYG, or an exchange's ticker of up to five, as in USDT"),
        )
        .with_params(serde_json::json!({ "currency": raw }))
    })
}

/// The currency a person reads their money in, and whether they chose it -
/// the one most of their accounts are in until they do.
async fn currency_of<L: Ledger, P: Portfolio>(state: &Dashboard<L, P>, owner: Uuid) -> AppResult<(String, bool)> {
    if let Some(person) = repository::person(&state.pool, owner).await? {
        return Ok((person.currency, person.chosen));
    }
    let accounts = state.ledger.accounts(owner).await.map_err(|status| ledger_down(&status))?;
    Ok((worth::commonest_currency(&accounts), false))
}

/// Records a person the first time they come, and has their history worked
/// out now rather than on the hour.
async fn welcome<L: Ledger, P: Portfolio>(state: &Dashboard<L, P>, owner: Uuid) -> AppResult<()> {
    if repository::person(&state.pool, owner).await?.is_some() {
        return Ok(());
    }
    let (currency, _) = currency_of(state, owner).await?;
    if repository::welcome(&state.pool, owner, &currency).await? {
        state.wake.notify_one();
    }
    Ok(())
}

/// What a person has now, how it is spread over their accounts, what they had
/// the last day they looked, and what is free to spend until payday.
///
/// Everything is in the person's currency: each account's money at the
/// ledger's rate, the positions on it at the portfolio's prices. An account
/// worth less than nothing - a loan, a card's debt, an overdraft - counts as
/// a liability, whatever its kind.
#[utoipa::path(
    get,
    path = "/api/v1/dashboard",
    tag = "dashboard",
    responses(
        (status = 200, description = "The first screen", body = Overview),
        (status = 503, description = "The ledger is not answering", body = austeris_common::error::ErrorBody),
    ),
)]
async fn overview<L: Ledger + Clone + 'static, P: Portfolio + Clone + 'static>(
    State(state): State<Dashboard<L, P>>,
    caller: Caller,
) -> AppResult<Json<Overview>> {
    let owner = caller.id();
    let today = today();
    let accounts = state.ledger.accounts(owner).await.map_err(|status| ledger_down(&status))?;
    let (currency, chosen) = match repository::person(&state.pool, owner).await? {
        Some(person) => (person.currency, person.chosen),
        None => (worth::commonest_currency(&accounts), false),
    };
    let day = worth::of_day(&state.ledger, &state.portfolio, &accounts, owner, today, true, &currency)
        .await
        .map_err(|status| ledger_down(&status))?;
    let groups: Vec<AccountGroup> = worth::groups(&day.accounts);

    let since = match repository::previous_visit(&state.pool, owner, today).await? {
        Some(visit) => {
            let kept = repository::history(&state.pool, owner, &currency, visit, visit).await?.pop();
            let then = match kept {
                Some(kept) => kept,
                None => {
                    worth::of_day(&state.ledger, &state.portfolio, &accounts, owner, visit, false, &currency)
                        .await
                        .map_err(|status| ledger_down(&status))?
                        .worth
                }
            };
            Some(Since { visit, worth: then })
        }
        None => None,
    };

    let payday = match repository::payday(&state.pool, owner).await? {
        Some(plan) => Some(payday(&state, owner, plan, &currency, today, &day).await?),
        None => None,
    };

    Ok(Json(Overview {
        chosen,
        worth: day.worth,
        groups,
        since,
        payday,
    }))
}

/// The kinds of account whose money is spent from day to day: what a day's
/// free money until payday is worked out from. A deposit, a broker's account
/// or a wallet is money put away, not money to live on.
const EVERYDAY_KINDS: [&str; 3] = ["cash", "bank", "card"];

/// What is free to spend on each day until payday.
async fn payday<L: Ledger, P: Portfolio>(
    state: &Dashboard<L, P>,
    owner: Uuid,
    plan: PaydayPlan,
    currency: &str,
    today: NaiveDate,
    day: &worth::Day,
) -> AppResult<Payday> {
    let mut left_out: Vec<String> = Vec::new();
    let mut available = Decimal::ZERO;
    for (account, worth) in day
        .accounts
        .iter()
        .filter(|(account, _)| !account.closed && EVERYDAY_KINDS.contains(&account.kind.as_str()))
    {
        match day.available.get(&account.id).copied().flatten() {
            Some(amount) => available += amount,
            None if worth.balance.is_zero() => {}
            None => push_once(&mut left_out, &account.currency),
        }
    }

    let bills = repository::bills(&state.pool, owner).await?;
    let mut bills_total = Decimal::ZERO;
    for bill in bills.iter().filter(|bill| bill.due_on >= today && bill.due_on <= plan.on_date) {
        if bill.currency == currency {
            bills_total += bill.amount;
            continue;
        }
        match state
            .ledger
            .rate(&bill.currency, currency, today)
            .await
            .map_err(|status| ledger_down(&status))?
        {
            Some(rate) => bills_total += bill.amount * rate,
            None => push_once(&mut left_out, &bill.currency),
        }
    }

    let days = (plan.on_date - today).num_days();
    let round = |amount: Decimal| austeris_ledger::currency::round(amount, currency).normalize();
    let per_day = (days > 0).then(|| round((available - bills_total) / Decimal::from(days)));
    Ok(Payday {
        on: plan.on_date,
        days,
        amount: plan.amount.map(|amount| amount.normalize()),
        amount_currency: plan.currency,
        available: round(available),
        bills_total: round(bills_total),
        per_day,
        currency: currency.to_owned(),
        bills,
        left_out,
    })
}

fn push_once(list: &mut Vec<String>, item: &str) {
    if !list.iter().any(|known| known == item) {
        list.push(item.to_owned());
    }
}

/// Which days of a history are asked for.
#[derive(Debug, Deserialize, utoipa::IntoParams)]
pub struct HistoryQuery {
    /// From this day. A year before `to` when omitted.
    pub from: Option<NaiveDate>,
    /// Up to this day. Today when omitted.
    pub to: Option<NaiveDate>,
}

/// What the person was worth at the end of each day, in their currency.
///
/// Each day is kept once it is worked out: today again every hour, the week
/// before it too, since late entries still change it, and older days as they
/// were taken. A person's first visit has their year worked out back to the
/// start of their books, in the background - until it is, the days are not
/// there yet.
#[utoipa::path(
    get,
    path = "/api/v1/dashboard/worth",
    tag = "dashboard",
    params(HistoryQuery),
    responses(
        (status = 200, description = "The days worked out, oldest first", body = History),
        (status = 400, description = "The window ends before it starts", body = austeris_common::error::ErrorBody),
    ),
)]
async fn history<L: Ledger + Clone + 'static, P: Portfolio + Clone + 'static>(
    State(state): State<Dashboard<L, P>>,
    caller: Caller,
    Query(query): Query<HistoryQuery>,
) -> AppResult<Json<History>> {
    let to = query.to.unwrap_or_else(today);
    let from = query.from.unwrap_or_else(|| to - Days::new(HISTORY_DAYS));
    if from > to {
        return Err(
            AppError::bad_request(Code::RequestBackwardsWindow, anyhow::anyhow!("the window ends before it starts"))
                .with_params(serde_json::json!({ "from": from.to_string(), "to": to.to_string() })),
        );
    }
    let (currency, _) = currency_of(&state, caller.id()).await?;
    let days = repository::history(&state.pool, caller.id(), &currency, from, to).await?;
    Ok(Json(History { currency, days }))
}

/// The currency a person reads their money in.
#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Reading {
    /// Every total of theirs is added up in it.
    pub currency: String,
    /// Whether they chose it, or it is the one most of their accounts are in.
    #[serde(default)]
    pub chosen: bool,
}

/// The currency every total of the person's is added up in.
#[utoipa::path(
    get,
    path = "/api/v1/dashboard/currency",
    tag = "dashboard",
    responses((status = 200, description = "Their currency", body = Reading)),
)]
async fn read_currency<L: Ledger + Clone + 'static, P: Portfolio + Clone + 'static>(
    State(state): State<Dashboard<L, P>>,
    caller: Caller,
) -> AppResult<Json<Reading>> {
    let (currency, chosen) = currency_of(&state, caller.id()).await?;
    Ok(Json(Reading { currency, chosen }))
}

/// What choosing a currency carries.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct Choice {
    /// The currency, as a code.
    pub currency: String,
}

/// Chooses the currency every total of the person's is added up in.
///
/// Their history is worked out again in it, in the background: one history,
/// in one currency, each day at that day's rates.
#[utoipa::path(
    put,
    path = "/api/v1/dashboard/currency",
    tag = "dashboard",
    request_body = Choice,
    responses(
        (status = 200, description = "Chosen", body = Reading),
        (status = 400, description = "Not a currency code", body = austeris_common::error::ErrorBody),
    ),
)]
async fn choose_currency<L: Ledger + Clone + 'static, P: Portfolio + Clone + 'static>(
    State(state): State<Dashboard<L, P>>,
    caller: Caller,
    Json(choice): Json<Choice>,
) -> AppResult<Json<Reading>> {
    let currency = currency_code(&choice.currency)?;
    if repository::choose_currency(&state.pool, caller.id(), &currency).await? {
        state.wake.notify_one();
    }
    Ok(Json(Reading { currency, chosen: true }))
}

/// What recording a visit answers.
#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Visited {
    /// The last day before today the person looked; absent the first time.
    pub previous: Option<NaiveDate>,
}

/// Records that the person opened the dashboard today.
///
/// "Since you were last here" is since the latest day before today they did.
/// The first visit also starts their history, worked out back to the start
/// of their books.
#[utoipa::path(
    post,
    path = "/api/v1/dashboard/visits",
    tag = "dashboard",
    responses(
        (status = 200, description = "Recorded", body = Visited),
        (status = 503, description = "The ledger is not answering", body = austeris_common::error::ErrorBody),
    ),
)]
async fn visit<L: Ledger + Clone + 'static, P: Portfolio + Clone + 'static>(State(state): State<Dashboard<L, P>>, caller: Caller) -> AppResult<Json<Visited>> {
    welcome(&state, caller.id()).await?;
    let previous = repository::visit(&state.pool, caller.id(), today()).await?;
    Ok(Json(Visited { previous }))
}

/// When the person is next paid.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct PaydayBody {
    /// The day the money is expected: today or later.
    pub on: NaiveDate,
    /// What is expected to arrive; omitted when not said.
    #[serde(default, with = "rust_decimal::serde::str_option")]
    #[schema(value_type = Option<String>, example = "1500")]
    pub amount: Option<Decimal>,
    /// The currency of `amount`; required with it.
    pub currency: Option<String>,
}

/// Says when the person is next paid, and what they expect.
///
/// Said by hand until regular income knows it. Each day's free money is then
/// what the everyday accounts have available, less the bills due by then,
/// over the days left.
#[utoipa::path(
    put,
    path = "/api/v1/dashboard/payday",
    tag = "dashboard",
    request_body = PaydayBody,
    responses(
        (status = 204, description = "Said"),
        (status = 400, description = "The day has passed, or the amount is not more than nothing or has no currency", body = austeris_common::error::ErrorBody),
    ),
)]
async fn set_payday<L: Ledger + Clone + 'static, P: Portfolio + Clone + 'static>(
    State(state): State<Dashboard<L, P>>,
    caller: Caller,
    Json(body): Json<PaydayBody>,
) -> AppResult<StatusCode> {
    let today = today();
    if body.on < today {
        return Err(
            AppError::bad_request(Code::PaydayPassed, anyhow::anyhow!("that day has passed")).with_params(serde_json::json!({ "on": body.on.to_string() }))
        );
    }
    let (amount, currency) = match (body.amount, body.currency.as_deref()) {
        (None, None) => (None, None),
        (Some(amount), Some(currency)) => {
            if amount <= Decimal::ZERO {
                return Err(AppError::bad_request(
                    Code::AmountNotPositive,
                    anyhow::anyhow!("what is expected is more than nothing"),
                ));
            }
            (Some(amount), Some(currency_code(currency)?))
        }
        (Some(_), None) | (None, Some(_)) => {
            return Err(AppError::bad_request(
                Code::PaydayAmountWithoutCurrency,
                anyhow::anyhow!("an amount and its currency come together"),
            ));
        }
    };
    welcome(&state, caller.id()).await?;
    repository::set_payday(
        &state.pool,
        caller.id(),
        &PaydayPlan {
            on_date: body.on,
            amount,
            currency,
        },
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Forgets the person's payday, and the bills before it.
#[utoipa::path(
    delete,
    path = "/api/v1/dashboard/payday",
    tag = "dashboard",
    responses(
        (status = 204, description = "Forgotten"),
        (status = 404, description = "No payday was said", body = austeris_common::error::ErrorBody),
    ),
)]
async fn forget_payday<L: Ledger + Clone + 'static, P: Portfolio + Clone + 'static>(
    State(state): State<Dashboard<L, P>>,
    caller: Caller,
) -> AppResult<StatusCode> {
    if repository::forget_payday(&state.pool, caller.id()).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(AppError::not_found(Code::PaydayNotSet, anyhow::anyhow!("no payday was said")))
    }
}

/// A bill to pay before payday.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct NewBill {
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

/// Records a bill to pay before payday: what each day's free money is worked
/// out after.
#[utoipa::path(
    post,
    path = "/api/v1/dashboard/payday/bills",
    tag = "dashboard",
    request_body = NewBill,
    responses(
        (status = 201, description = "Recorded", body = Bill),
        (status = 400, description = "No name, an amount that is not more than nothing, or not a currency", body = austeris_common::error::ErrorBody),
        (status = 409, description = "No payday was said for it to come before", body = austeris_common::error::ErrorBody),
    ),
)]
async fn add_bill<L: Ledger + Clone + 'static, P: Portfolio + Clone + 'static>(
    State(state): State<Dashboard<L, P>>,
    caller: Caller,
    Json(bill): Json<NewBill>,
) -> AppResult<(StatusCode, Json<Bill>)> {
    let name = bill.name.trim();
    if name.is_empty() {
        return Err(AppError::bad_request(Code::BillNameRequired, anyhow::anyhow!("a bill needs a name")));
    }
    if bill.amount <= Decimal::ZERO {
        return Err(AppError::bad_request(
            Code::AmountNotPositive,
            anyhow::anyhow!("a bill is of more than nothing"),
        ));
    }
    let currency = currency_code(&bill.currency)?;
    if repository::payday(&state.pool, caller.id()).await?.is_none() {
        return Err(AppError::conflict(
            Code::PaydayNotSet,
            anyhow::anyhow!("a bill comes before a payday, and none was said"),
        ));
    }
    let added = repository::add_bill(&state.pool, caller.id(), name, bill.amount, &currency, bill.due_on).await?;
    Ok((StatusCode::CREATED, Json(added)))
}

/// Forgets a bill.
#[utoipa::path(
    delete,
    path = "/api/v1/dashboard/payday/bills/{id}",
    tag = "dashboard",
    params(("id" = Uuid, Path, description = "The bill")),
    responses(
        (status = 204, description = "Forgotten"),
        (status = 404, description = "No such bill", body = austeris_common::error::ErrorBody),
    ),
)]
async fn remove_bill<L: Ledger + Clone + 'static, P: Portfolio + Clone + 'static>(
    State(state): State<Dashboard<L, P>>,
    caller: Caller,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    if repository::remove_bill(&state.pool, caller.id(), id).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(AppError::not_found(Code::BillNotFound, anyhow::anyhow!("no such bill")))
    }
}

/// This service's share of the platform's `OpenAPI` document.
#[derive(utoipa::OpenApi)]
#[openapi(
    paths(overview, history, read_currency, choose_currency, visit, set_payday, forget_payday, add_bill, remove_bill),
    components(schemas(
        Overview,
        Worth,
        AccountGroup,
        AccountWorth,
        Since,
        Payday,
        Bill,
        History,
        Reading,
        Choice,
        Visited,
        PaydayBody,
        NewBill,
    )),
    tags((name = "dashboard", description = "Everything a person has, in one currency: what they are worth now and day by day, how it is spread over their accounts, what changed since they last looked, and what is free to spend until payday")),
)]
pub struct ApiDoc;
