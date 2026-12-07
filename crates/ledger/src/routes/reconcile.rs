//! Reconciling an account over HTTP, its balance day by day, and the days on
//! which nothing was recorded.

use austeris_common::extract::{Json, Path, Query};
use austeris_common::{AppError, AppResult, Caller, Code};
use axum::extract::State;
use axum::http::StatusCode;
use chrono::{Datelike, Days, NaiveDate};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use super::today;
use crate::currency;
use crate::model::{AccountDay, Reconciliation};
use crate::repository::{self, Reconciling};

/// What reconciling an account carries.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct ReconcileBody {
    /// What the account held at the end of the day, as the bank shows it:
    /// posted, held payments not taken off.
    #[serde(with = "rust_decimal::serde::str")]
    #[schema(value_type = String, example = "1250.00")]
    pub balance: Decimal,
    /// The day it was read. Today when omitted.
    pub on: Option<NaiveDate>,
}

/// Records what an account held at the end of a day, as its bank says, and
/// brings the books in line with it.
///
/// When the books' posted balance that day differs, the difference is posted
/// the same day: an entry named `Reconciliation` between the account and the
/// ledger's category for money the books missed (`unaccounted`, made on first
/// use). Its `entry_id` is in the answer. A difference of nothing posts
/// nothing, and the account is reconciled all the same.
#[utoipa::path(
    post,
    path = "/api/v1/ledger/accounts/{id}/reconciliations",
    tag = "ledger",
    params(("id" = Uuid, Path, description = "The account")),
    request_body = ReconcileBody,
    responses(
        (status = 201, description = "Recorded, with the difference it posted", body = Reconciliation),
        (status = 400, description = "The account is closed, the day has not come, the balance has more decimal places than the currency, or the category for the difference is taken", body = austeris_common::error::ErrorBody),
        (status = 404, description = "No such account", body = austeris_common::error::ErrorBody),
    ),
)]
pub async fn reconcile(
    State(pool): State<PgPool>,
    caller: Caller,
    Path(id): Path<Uuid>,
    Json(body): Json<ReconcileBody>,
) -> AppResult<(StatusCode, Json<Reconciliation>)> {
    let on = body.on.unwrap_or_else(today);
    // A day later than the server's: somewhere east of it, tomorrow has come.
    if on > today() + Days::new(1) {
        return Err(AppError::bad_request(
            Code::ReconciliationFutureDay,
            anyhow::anyhow!("{on} has not come yet; a balance is read on a day that has"),
        )
        .with_params(json!({ "day": on.to_string() })));
    }

    let account = repository::account(&pool, caller.id(), id)
        .await?
        .ok_or_else(|| AppError::not_found(Code::AccountNotFound, anyhow::anyhow!("no such account")))?;
    if currency::round(body.balance, &account.currency) != body.balance {
        return Err(AppError::bad_request(
            Code::AmountTooPrecise,
            anyhow::anyhow!(
                "{} is not an amount of {}: it has more decimal places than {} does",
                body.balance,
                account.currency,
                account.currency
            ),
        )
        .with_params(json!({ "amount": body.balance.to_string(), "currency": account.currency })));
    }

    match repository::reconcile(&pool, caller.id(), &caller.into(), id, on, body.balance).await? {
        Reconciling::Done(reconciliation) => Ok((StatusCode::CREATED, Json(reconciliation))),
        Reconciling::NoAccount => Err(AppError::not_found(Code::AccountNotFound, anyhow::anyhow!("no such account"))),
        Reconciling::Closed(name) => Err(AppError::bad_request(
            Code::ReconciliationClosedAccount,
            anyhow::anyhow!("{name} is closed; reopen it to reconcile it"),
        )
        .with_params(json!({ "name": name }))),
        Reconciling::NoCategory(error) => Err(AppError::bad_request(Code::CategoryUnaccountedBlocked, error)),
    }
}

/// Every reconciliation of an account, the latest first.
///
/// Each says how far the books have moved since it was made (`off_by`): zero
/// while nothing on or before its day has changed; otherwise the sum of what
/// was recorded late, changed or deleted on those days.
#[utoipa::path(
    get,
    path = "/api/v1/ledger/accounts/{id}/reconciliations",
    tag = "ledger",
    params(("id" = Uuid, Path, description = "The account")),
    responses(
        (status = 200, description = "The latest first", body = Vec<Reconciliation>),
        (status = 404, description = "No such account", body = austeris_common::error::ErrorBody),
    ),
)]
pub async fn reconciliations(State(pool): State<PgPool>, caller: Caller, Path(id): Path<Uuid>) -> AppResult<Json<Vec<Reconciliation>>> {
    repository::reconciliations(&pool, caller.id(), id)
        .await?
        .map(Json)
        .ok_or_else(|| AppError::not_found(Code::AccountNotFound, anyhow::anyhow!("no such account")))
}

/// Takes a reconciliation back, with the entry that posted its difference:
/// that goes to the trash, and can come back from it.
#[utoipa::path(
    delete,
    path = "/api/v1/ledger/reconciliations/{id}",
    tag = "ledger",
    params(("id" = Uuid, Path, description = "The reconciliation")),
    responses(
        (status = 204, description = "Taken back"),
        (status = 404, description = "No such reconciliation", body = austeris_common::error::ErrorBody),
    ),
)]
pub async fn delete_reconciliation(State(pool): State<PgPool>, caller: Caller, Path(id): Path<Uuid>) -> AppResult<StatusCode> {
    if repository::delete_reconciliation(&pool, caller.id(), &caller.into(), id).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(AppError::not_found(Code::ReconciliationNotFound, anyhow::anyhow!("no such reconciliation")))
    }
}

/// Which days are asked for.
#[derive(Debug, Deserialize, utoipa::IntoParams)]
pub struct DaysQuery {
    /// The first day. Ninety-one days before `to` when omitted, so a quarter
    /// is shown.
    pub from: Option<NaiveDate>,
    /// The last day. Today when omitted.
    pub to: Option<NaiveDate>,
}

/// An account's balance at the end of each day.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct AccountBalances {
    /// Which account.
    pub account_id: Uuid,
    /// What its balances are in.
    pub currency: String,
    /// The first day the account's books say anything about - the earlier of
    /// the day it was opened and its first entry's. No day before it is
    /// listed.
    pub since: NaiveDate,
    /// Every day from `from` (or `since`, when later) to `to`, oldest first.
    pub days: Vec<AccountDay>,
}

/// How many months a window of balances or gaps may span: ten years, as the
/// months of money coming and going may.
const MAX_MONTHS: i32 = 120;

/// The window a query asks for, with `back` days before `to` when it names
/// no start, refused when it runs backwards or spans more than ten years.
fn window(from: Option<NaiveDate>, to: NaiveDate, back: u64) -> AppResult<(NaiveDate, NaiveDate)> {
    let from = from.unwrap_or_else(|| to - Days::new(back));
    if from > to {
        return Err(
            AppError::bad_request(Code::RequestBackwardsWindow, anyhow::anyhow!("the window ends before it starts"))
                .with_params(json!({ "from": from.to_string(), "to": to.to_string() })),
        );
    }
    let months = (to.year() - from.year()) * 12 + i32::try_from(to.month()).unwrap_or(12) - i32::try_from(from.month()).unwrap_or(1) + 1;
    if months > MAX_MONTHS {
        return Err(AppError::bad_request(
            Code::RequestWindowTooWide,
            anyhow::anyhow!("a window of days spans at most {MAX_MONTHS} months"),
        )
        .with_params(json!({ "months": months, "max": MAX_MONTHS })));
    }
    Ok((from, to))
}

/// An account's posted balance at the end of every day of a window: how it
/// went, for a line of it.
///
/// The balance is the one the accounts list shows - lines the bank had posted
/// by the end of the day - so the line's last day is the account's balance.
#[utoipa::path(
    get,
    path = "/api/v1/ledger/accounts/{id}/balances",
    tag = "ledger",
    params(("id" = Uuid, Path, description = "The account"), DaysQuery),
    responses(
        (status = 200, description = "Every day of the window the account's books cover, oldest first", body = AccountBalances),
        (status = 400, description = "The window ends before it starts, or spans more than ten years", body = austeris_common::error::ErrorBody),
        (status = 404, description = "No such account", body = austeris_common::error::ErrorBody),
    ),
)]
pub async fn account_balances(
    State(pool): State<PgPool>,
    caller: Caller,
    Path(id): Path<Uuid>,
    Query(query): Query<DaysQuery>,
) -> AppResult<Json<AccountBalances>> {
    let (from, to) = window(query.from, query.to.unwrap_or_else(today), 91)?;
    let found = repository::account_days(&pool, caller.id(), id, from, to)
        .await?
        .ok_or_else(|| AppError::not_found(Code::AccountNotFound, anyhow::anyhow!("no such account")))?;
    Ok(Json(AccountBalances {
        account_id: id,
        currency: found.currency,
        since: found.since,
        days: found.days,
    }))
}

/// Which days to look for gaps in.
#[derive(Debug, Deserialize, utoipa::IntoParams)]
pub struct GapsQuery {
    /// The first day. Six days before `to` when omitted, so a week is looked
    /// at.
    pub from: Option<NaiveDate>,
    /// The last day. Yesterday when omitted: today is not over.
    pub to: Option<NaiveDate>,
}

/// The days nothing was recorded on.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct Gaps {
    /// The first day looked at: `from`, or the day the books begin when that
    /// is later.
    pub from: NaiveDate,
    /// The last day looked at.
    pub to: NaiveDate,
    /// The days with no entry at all, oldest first.
    pub days: Vec<NaiveDate>,
}

/// The days on which nothing at all was recorded - a Tuesday with no entry is
/// most often a Tuesday whose spending nobody wrote down.
///
/// Every entry counts, whoever posted it. No day before the person's books
/// begin is a gap.
#[utoipa::path(
    get,
    path = "/api/v1/ledger/gaps",
    tag = "ledger",
    params(GapsQuery),
    responses(
        (status = 200, description = "The days with nothing recorded, oldest first", body = Gaps),
        (status = 400, description = "The window ends before it starts, or spans more than ten years", body = austeris_common::error::ErrorBody),
    ),
)]
pub async fn gaps(State(pool): State<PgPool>, caller: Caller, Query(query): Query<GapsQuery>) -> AppResult<Json<Gaps>> {
    let to = query.to.unwrap_or_else(|| today() - Days::new(1));
    let (from, to) = window(query.from, to, 6)?;
    let (from, days) = repository::gaps(&pool, caller.id(), from, to).await?;
    Ok(Json(Gaps { from, to, days }))
}
