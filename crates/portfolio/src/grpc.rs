//! The portfolio's gRPC surface: what the positions a person holds are worth,
//! for a service adding up everything they have.
//!
//! Amounts cross the wire as strings, because protobuf has no decimal type
//! and money that travels as a double is not the money anyone recorded
//! (ADR 0004).

use austeris_proto::portfolio::v1::portfolio_service_server::{PortfolioService, PortfolioServiceServer};
use austeris_proto::portfolio::v1::{AccountWorth, GetWorthRequest, GetWorthResponse};
use chrono::NaiveDate;
use sqlx::PgPool;
use tonic::{Request, Response, Status};
use uuid::Uuid;

use crate::services::{Books, Market};
use crate::value::{self, Unvalued};

/// The service implementation.
pub struct Service<B, M> {
    pool: PgPool,
    books: B,
    market: M,
}

impl<B: Books + Clone + 'static, M: Market + Clone + 'static> Service<B, M> {
    /// Wraps a pool and the peers a valuation asks as a gRPC service ready to
    /// be served.
    #[must_use]
    pub fn new(pool: PgPool, books: B, market: M) -> PortfolioServiceServer<Self> {
        PortfolioServiceServer::new(Self::in_process(pool, books, market))
    }

    /// The bare service, called in the same process without a socket: what
    /// the tests check the contract's answers with.
    #[must_use]
    pub fn in_process(pool: PgPool, books: B, market: M) -> Self {
        Self { pool, books, market }
    }
}

#[tonic::async_trait]
impl<B: Books + Clone + 'static, M: Market + Clone + 'static> PortfolioService for Service<B, M> {
    async fn get_worth(&self, request: Request<GetWorthRequest>) -> Result<Response<GetWorthResponse>, Status> {
        let request = request.into_inner();
        let owner: Uuid = request.owner_id.parse().map_err(|_| Status::invalid_argument("that is not a user id"))?;
        let on = if request.on.is_empty() {
            None
        } else {
            Some(
                request
                    .on
                    .parse::<NaiveDate>()
                    .map_err(|_| Status::invalid_argument("`on` is not a date (YYYY-MM-DD)"))?,
            )
        };
        let currency = austeris_ledger::currency::code(&request.currency)
            .ok_or_else(|| Status::invalid_argument(format!("`{}` is not a currency code", request.currency)))?;

        let worth = value::worth(&self.pool, &self.books, &self.market, owner, on, &currency)
            .await
            .map_err(|error| match error {
                // A peer that does not answer is this service unable to,
                // for now - not a fault in it.
                Unvalued::Ledger(status) | Unvalued::Market(status) => Status::unavailable(status.message().to_owned()),
                Unvalued::Here(error) => {
                    tracing::error!(error = format!("{error:#}"), "valuing positions failed");
                    Status::internal("valuing positions failed")
                }
            })?;
        Ok(Response::new(GetWorthResponse {
            accounts: worth
                .into_iter()
                .map(|account| AccountWorth {
                    account_id: account.account_id.to_string(),
                    value: account.value.to_string(),
                    unvalued: account.unvalued,
                    stale: account.stale,
                })
                .collect(),
        }))
    }
}
