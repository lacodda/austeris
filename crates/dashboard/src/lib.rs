//! The dashboard: everything a person has, in one currency, day by day - and
//! the few things only the first screen keeps.
//!
//! It owns no money. What accounts hold is the ledger's to say and what
//! positions are worth the portfolio's; this service asks both over their
//! contracts and adds them up (ADR 0020). What it keeps of its own is what
//! neither knows: the currency a person reads their money in, what they had
//! at the end of each day, the days they looked, and when they are next paid.

pub mod model;
pub mod peers;
pub mod repository;
pub mod routes;
pub mod snapshot;
pub mod worth;

use sqlx::migrate::Migrator;

/// The schema this service owns.
pub const SCHEMA: &str = "dashboard";

/// This service's migrations, embedded in the binary.
pub static MIGRATOR: Migrator = sqlx::migrate!("./migrations");
