//! Reading and writing this service's schema.

use std::collections::HashMap;

use anyhow::{Context, Result};
use austeris_common::Actor;
use chrono::NaiveDate;
use rust_decimal::Decimal;
use sqlx::types::Json;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::model::{
    Account, AccountKind, Attachment, Balance, Category, CounterpartyRef, Entry, EntryStatus, ExchangeRate, Flow, Line, LineSide, Place, Purpose, RateInForce,
    Reconciled,
};

mod attachments;
mod details;
mod history;
mod reconcile;
mod sorting;
mod templates;
mod totals;
mod trash;
mod whole;

pub use attachments::*;
pub use details::*;
pub use history::*;
pub use reconcile::*;
pub use sorting::*;
pub use templates::*;
pub use totals::*;
pub use trash::*;
pub use whole::*;

/// What an entry's header is read with: its own columns, who and where it was,
/// its tags and what is attached to it - everything but the lines, which come
/// in a query of their own.
macro_rules! header_select {
    () => {
        "SELECT e.id, e.occurred_on, e.status, e.cleared_on, e.description, e.source, e.kept,
                cp.id AS counterparty_id, cp.name AS counterparty_name,
                p.id AS place_id, p.country::text AS country, p.city,
                ARRAY(SELECT t.name FROM entry_tags et JOIN tags t ON t.id = et.tag_id
                       WHERE et.entry_id = e.id ORDER BY lower(t.name)) AS tags,
                COALESCE((SELECT jsonb_agg(jsonb_build_object('id', a.id, 'name', a.name, 'media_type', a.media_type,
                                                              'size', a.size, 'created_at', a.created_at)
                                           ORDER BY a.created_at, a.id)
                            FROM attachments a WHERE a.entry_id = e.id AND a.removed_at IS NULL), '[]'::jsonb) AS attachments
           FROM entries e
           LEFT JOIN counterparties cp ON cp.id = e.counterparty_id
           LEFT JOIN places p ON p.id = e.place_id"
    };
}

/// Every account a person has, open ones first, in the order they keep them.
///
/// # Errors
///
/// Returns an error when the query fails.
pub async fn accounts(pool: &PgPool, owner_id: Uuid) -> Result<Vec<Account>> {
    sqlx::query_as(
        "SELECT id, kind, name, currency, opening_balance, closed_at
         FROM accounts WHERE owner_id = $1
         ORDER BY closed_at NULLS FIRST, position, lower(name), id",
    )
    .bind(owner_id)
    .fetch_all(pool)
    .await
    .context("listing accounts")
}

/// The first day a person's books say anything about: the earlier of their
/// first entry's day and the day their first account was opened; `None` when
/// they have neither.
///
/// # Errors
///
/// Returns an error when the query fails.
pub async fn books_since(pool: &PgPool, owner_id: Uuid) -> Result<Option<NaiveDate>> {
    sqlx::query_scalar(
        "SELECT LEAST((SELECT min(occurred_on) FROM entries WHERE owner_id = $1),
                      (SELECT min((created_at AT TIME ZONE 'UTC')::date) FROM accounts WHERE owner_id = $1))",
    )
    .bind(owner_id)
    .fetch_one(pool)
    .await
    .context("reading when the books begin")
}

/// Puts a person's accounts in the order given: every one of theirs, open or
/// closed, each once. `false`, and nothing changed, when the ids are not that.
///
/// # Errors
///
/// Returns an error when the write fails.
pub async fn order_accounts(pool: &PgPool, owner_id: Uuid, ids: &[Uuid]) -> Result<bool> {
    let mut transaction = pool.begin().await.context("opening a transaction")?;
    let mut theirs: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM accounts WHERE owner_id = $1 FOR UPDATE")
        .bind(owner_id)
        .fetch_all(&mut *transaction)
        .await
        .context("reading the accounts to order")?;
    let mut given = ids.to_vec();
    theirs.sort_unstable();
    given.sort_unstable();
    if theirs != given {
        return Ok(false);
    }
    sqlx::query(
        "UPDATE accounts a SET position = o.position - 1, updated_at = now()
           FROM unnest($2::uuid[]) WITH ORDINALITY AS o(id, position)
          WHERE a.owner_id = $1 AND a.id = o.id",
    )
    .bind(owner_id)
    .bind(ids)
    .execute(&mut *transaction)
    .await
    .context("ordering accounts")?;
    transaction.commit().await.context("ordering accounts")?;
    Ok(true)
}

/// One account, if it is this person's.
///
/// The owner is part of the lookup rather than checked afterwards: a query that
/// can return another person's row is one that eventually does.
///
/// # Errors
///
/// Returns an error when the query fails.
pub async fn account(pool: &PgPool, owner_id: Uuid, id: Uuid) -> Result<Option<Account>> {
    sqlx::query_as("SELECT id, kind, name, currency, opening_balance, closed_at FROM accounts WHERE owner_id = $1 AND id = $2")
        .bind(owner_id)
        .bind(id)
        .fetch_optional(pool)
        .await
        .context("reading an account")
}

/// The account a name refers to, matched as a person would write it.
///
/// Used by the one-line parser's caller: `45000 food from cash` names an
/// account by what the person calls it, not by a uuid.
///
/// # Errors
///
/// Returns an error when the query fails.
pub async fn account_by_name(pool: &PgPool, owner_id: Uuid, name: &str) -> Result<Option<Account>> {
    sqlx::query_as(
        "SELECT id, kind, name, currency, opening_balance, closed_at
         FROM accounts WHERE owner_id = $1 AND lower(name) = lower($2)",
    )
    .bind(owner_id)
    .bind(name)
    .fetch_optional(pool)
    .await
    .context("reading an account by name")
}

/// Creates an account.
///
/// # Errors
///
/// Returns an error when the insert fails, including when the person already
/// has one by that name.
pub async fn create_account(pool: &PgPool, owner_id: Uuid, kind: AccountKind, name: &str, currency: &str, opening_balance: Decimal) -> Result<Account> {
    sqlx::query_as(
        "INSERT INTO accounts (owner_id, kind, name, currency, opening_balance) VALUES ($1, $2, $3, $4, $5)
         RETURNING id, kind, name, currency, opening_balance, closed_at",
    )
    .bind(owner_id)
    .bind(kind)
    .bind(name)
    .bind(currency)
    .bind(opening_balance)
    .fetch_one(pool)
    .await
    .context("creating an account")
}

/// Closes an account, or reopens it.
///
/// # Errors
///
/// Returns an error when the update fails.
pub async fn set_account_closed(pool: &PgPool, owner_id: Uuid, id: Uuid, closed: bool) -> Result<Option<Account>> {
    sqlx::query_as(
        "UPDATE accounts SET closed_at = CASE WHEN $3 THEN now() ELSE NULL END, updated_at = now()
         WHERE owner_id = $1 AND id = $2
         RETURNING id, kind, name, currency, opening_balance, closed_at",
    )
    .bind(owner_id)
    .bind(id)
    .bind(closed)
    .fetch_optional(pool)
    .await
    .context("closing an account")
}

/// Every category a person has, parents before their children.
///
/// # Errors
///
/// Returns an error when the query fails.
pub async fn categories(pool: &PgPool, owner_id: Uuid) -> Result<Vec<Category>> {
    sqlx::query_as(
        "SELECT id, parent_id, flow, name, purpose, module FROM categories WHERE owner_id = $1
         ORDER BY flow, parent_id NULLS FIRST, lower(name)",
    )
    .bind(owner_id)
    .fetch_all(pool)
    .await
    .context("listing categories")
}

/// The category a name refers to.
///
/// A leaf's own name is enough (`food`), and so is a path (`living/food`): a
/// person typing a line says the shortest thing that identifies it. When two
/// leaves share a name under different parents, the path is what tells them
/// apart, and a bare name matching both returns neither - answering with one of
/// them silently files the money in the wrong place.
///
/// Each part is matched by the key a typed name is - lower case, without
/// spaces or punctuation, as `@casarica` finds "Casa Rica" - because a line is
/// read word by word: `eatingout`, `eating-out` and `Eating out` are one
/// category, and "Eating out" can be named in a line at all.
///
/// # Errors
///
/// Returns an error when the query fails.
pub async fn category_by_name(pool: &PgPool, owner_id: Uuid, name: &str) -> Result<CategoryMatch> {
    // A path is resolved by walking it: `living/food` is `food` whose parent is
    // `living`. Done in one query with a recursive CTE, because doing it in
    // Rust would be a round trip per segment. A part with no letter or digit
    // in it has no key, and would otherwise find a category that has none.
    let segments: Vec<String> = name
        .split('/')
        .map(|part| part.trim().to_owned())
        .filter(|part| part.chars().any(char::is_alphanumeric))
        .collect();
    if segments.is_empty() {
        return Ok(CategoryMatch::None);
    }

    let matches: Vec<Category> = if segments.len() == 1 {
        sqlx::query_as("SELECT id, parent_id, flow, name, purpose, module FROM categories WHERE owner_id = $1 AND typed_key(name) = typed_key($2)")
            .bind(owner_id)
            .bind(&segments[0])
            .fetch_all(pool)
            .await
            .context("reading a category by name")?
    } else {
        sqlx::query_as(
            "WITH RECURSIVE walked AS (
                 SELECT c.id, c.parent_id, c.flow, c.name, c.purpose, c.module, 1 AS depth
                   FROM categories c
                  WHERE c.owner_id = $1 AND c.parent_id IS NULL AND typed_key(c.name) = typed_key(($2::text[])[1])
                 UNION ALL
                 SELECT c.id, c.parent_id, c.flow, c.name, c.purpose, c.module, w.depth + 1
                   FROM categories c
                   JOIN walked w ON c.parent_id = w.id
                  WHERE c.owner_id = $1 AND typed_key(c.name) = typed_key(($2::text[])[w.depth + 1])
             )
             SELECT id, parent_id, flow, name, purpose, module FROM walked WHERE depth = array_length($2::text[], 1)",
        )
        .bind(owner_id)
        .bind(&segments)
        .fetch_all(pool)
        .await
        .context("reading a category by path")?
    };

    Ok(match <[Category; 1]>::try_from(matches) {
        Ok([only]) => CategoryMatch::One(Box::new(only)),
        Err(rest) if rest.is_empty() => CategoryMatch::None,
        // Several leaves share this name. Picking one would file the money
        // somewhere the person did not say; the names are handed back so the
        // caller can ask which.
        Err(rest) => CategoryMatch::Several(rest.into_iter().map(|category| category.name).collect()),
    })
}

/// The category the ledger keeps for a purpose, when the person has it yet.
///
/// Read only: [`purpose_category`] creates it on first use, which is for a
/// writer that is about to file something under it.
///
/// # Errors
///
/// Returns an error when the query fails.
pub async fn category_for(pool: &PgPool, owner_id: Uuid, purpose: Purpose) -> Result<Option<Category>> {
    sqlx::query_as("SELECT id, parent_id, flow, name, purpose, module FROM categories WHERE owner_id = $1 AND purpose = $2")
        .bind(owner_id)
        .bind(purpose)
        .fetch_optional(pool)
        .await
        .context("finding the ledger's own category")
}

/// What looking a category up by name found.
#[derive(Debug)]
pub enum CategoryMatch {
    /// Exactly one.
    One(Box<Category>),
    /// None by that name.
    None,
    /// Several, by their names. Ambiguous on purpose rather than resolved.
    Several(Vec<String>),
}

/// Creates a category.
///
/// # Errors
///
/// Returns an error when the insert fails, including when a sibling already has
/// that name.
pub async fn create_category(pool: &PgPool, owner_id: Uuid, parent_id: Option<Uuid>, flow: Flow, name: &str) -> Result<Category> {
    sqlx::query_as(
        "INSERT INTO categories (owner_id, parent_id, flow, name) VALUES ($1, $2, $3, $4)
         RETURNING id, parent_id, flow, name, purpose, module",
    )
    .bind(owner_id)
    .bind(parent_id)
    .bind(flow)
    .bind(name)
    .fetch_one(pool)
    .await
    .context("creating a category")
}

/// The category the ledger files something under, created on first use.
///
/// Found by purpose, so a person who renamed "Exchange fees" to "Bank cuts" or
/// moved it under "Finance" still has their fees land in it. On first use it is
/// created at the root under its default name - or, when the person already has
/// a root expense category by that name, that one is adopted rather than a
/// second made beside it.
///
/// # Errors
///
/// Returns an error when the person has a root category by the default name
/// that is money coming in, which cannot hold fees, or when a write fails.
pub async fn purpose_category(pool: &PgPool, owner_id: Uuid, purpose: Purpose) -> Result<Category> {
    let by_purpose = || async {
        sqlx::query_as::<_, Category>("SELECT id, parent_id, flow, name, purpose, module FROM categories WHERE owner_id = $1 AND purpose = $2")
            .bind(owner_id)
            .bind(purpose)
            .fetch_optional(pool)
            .await
            .context("finding the ledger's own category")
    };

    if let Some(found) = by_purpose().await? {
        return Ok(found);
    }

    // `ON CONFLICT DO NOTHING` without a target: the insert can collide on the
    // name (the person made one by hand) or on the purpose (a concurrent
    // exchange got here first), and both are settled below rather than raised.
    let created: Option<Category> = sqlx::query_as(
        "INSERT INTO categories (owner_id, parent_id, flow, name, purpose) VALUES ($1, NULL, $2, $3, $4)
         ON CONFLICT DO NOTHING
         RETURNING id, parent_id, flow, name, purpose, module",
    )
    .bind(owner_id)
    .bind(purpose.flow())
    .bind(purpose.default_name())
    .bind(purpose)
    .fetch_optional(pool)
    .await
    .context("creating the ledger's own category")?;
    if let Some(created) = created {
        return Ok(created);
    }
    if let Some(found) = by_purpose().await? {
        return Ok(found);
    }

    let adopted: Option<Category> = sqlx::query_as(
        "UPDATE categories SET purpose = $4, updated_at = now()
          WHERE owner_id = $1 AND parent_id IS NULL AND lower(name) = lower($3) AND flow = $2 AND purpose IS NULL AND module IS NULL
          RETURNING id, parent_id, flow, name, purpose, module",
    )
    .bind(owner_id)
    .bind(purpose.flow())
    .bind(purpose.default_name())
    .bind(purpose)
    .fetch_optional(pool)
    .await
    .context("adopting a category for the ledger's use")?;

    adopted.ok_or_else(|| {
        anyhow::anyhow!(
            "a root category called `{}` is money coming in, or a module's; rename it so the ledger can keep its own",
            purpose.default_name()
        )
    })
}

/// A category a module files money under, as the module names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleCategory {
    /// The module: the name it signs its entries with.
    pub module: String,
    /// The module's own name for the category: `fees`.
    pub key: String,
    /// What it is called when it is made, before anyone renames it.
    pub name: String,
    /// Whether it is money in or out.
    pub flow: Flow,
}

/// Why a module's category could not be had.
#[derive(Debug, thiserror::Error)]
#[error("a root category called `{name}` is {held}; rename it so {module} can keep a category of its own")]
pub struct ModuleCategoryTaken {
    /// The name the module suggested.
    pub name: String,
    /// The module.
    pub module: String,
    /// What the person's category by that name is instead.
    pub held: &'static str,
}

/// The category a module files under, made on first use.
///
/// Found by the module and its key, so a person who renamed "Trading fees" or
/// moved it under "Finance" still has their fees land in it. On first use it is
/// made at the root under the name the module suggests - or, when the person
/// already has a root category by that name and flow that nothing else keeps,
/// that one is taken for it rather than a second made beside it.
///
/// # Errors
///
/// Returns [`ModuleCategoryTaken`] when the person's root category by that
/// name is money the other way, or kept for something else, and an error when
/// a write fails.
pub async fn module_category(pool: &PgPool, owner_id: Uuid, wanted: &ModuleCategory) -> Result<Category> {
    let kept = || async {
        sqlx::query_as::<_, Category>(
            "SELECT id, parent_id, flow, name, purpose, module FROM categories WHERE owner_id = $1 AND module = $2 AND module_key = $3",
        )
        .bind(owner_id)
        .bind(&wanted.module)
        .bind(&wanted.key)
        .fetch_optional(pool)
        .await
        .context("finding a module's category")
    };

    if let Some(found) = kept().await? {
        return Ok(found);
    }

    // The person's own root category by that name, when it is free to take.
    let adopted: Option<Category> = sqlx::query_as(
        "UPDATE categories SET module = $4, module_key = $5, updated_at = now()
          WHERE owner_id = $1 AND parent_id IS NULL AND lower(name) = lower($3) AND flow = $2 AND purpose IS NULL AND module IS NULL
          RETURNING id, parent_id, flow, name, purpose, module",
    )
    .bind(owner_id)
    .bind(wanted.flow)
    .bind(&wanted.name)
    .bind(&wanted.module)
    .bind(&wanted.key)
    .fetch_optional(pool)
    .await
    .context("taking a category for a module")?;
    if let Some(adopted) = adopted {
        return Ok(adopted);
    }

    // `ON CONFLICT DO NOTHING` without a target: the insert can collide on the
    // name (a category by it that could not be taken above) or on the key (a
    // concurrent entry got here first), and both are settled below.
    let created: Option<Category> = sqlx::query_as(
        "INSERT INTO categories (owner_id, parent_id, flow, name, module, module_key) VALUES ($1, NULL, $2, $3, $4, $5)
         ON CONFLICT DO NOTHING
         RETURNING id, parent_id, flow, name, purpose, module",
    )
    .bind(owner_id)
    .bind(wanted.flow)
    .bind(&wanted.name)
    .bind(&wanted.module)
    .bind(&wanted.key)
    .fetch_optional(pool)
    .await
    .context("making a module's category")?;
    if let Some(created) = created {
        return Ok(created);
    }
    if let Some(found) = kept().await? {
        return Ok(found);
    }

    let held: Option<(Flow, bool)> = sqlx::query_as(
        "SELECT flow, purpose IS NOT NULL OR module IS NOT NULL FROM categories WHERE owner_id = $1 AND parent_id IS NULL AND lower(name) = lower($2)",
    )
    .bind(owner_id)
    .bind(&wanted.name)
    .fetch_optional(pool)
    .await
    .context("reading the category in a module's way")?;
    Err(ModuleCategoryTaken {
        name: wanted.name.clone(),
        module: wanted.module.clone(),
        held: match held {
            Some((_, true)) => "kept for something else",
            Some((Flow::Income, false)) => "money coming in",
            Some((Flow::Expense, false)) => "money going out",
            None => "in the way",
        },
    }
    .into())
}

/// What a line is attributed to, as the code writing it states it.
///
/// An enum rather than two optional ids: a line naming both an account and a
/// category, or a conversion that names an account, cannot be built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// Money moving in or out of this account.
    Account(Uuid),
    /// Money earned from or spent on this category.
    Category(Uuid),
    /// Money changing currency inside the entry.
    Conversion,
    /// Money that became something a module holds, or came back from one.
    Holding,
    /// Money spent or earned, on what not yet said.
    Unsorted,
}

impl Side {
    /// The side's kind, as it is stored.
    #[must_use]
    pub fn kind(self) -> LineSide {
        match self {
            Self::Account(_) => LineSide::Account,
            Self::Category(_) => LineSide::Category,
            Self::Conversion => LineSide::Conversion,
            Self::Holding => LineSide::Holding,
            Self::Unsorted => LineSide::Unsorted,
        }
    }

    /// The side a stored line names, when its row says what it should.
    #[must_use]
    pub fn of(side: LineSide, account: Option<Uuid>, category: Option<Uuid>) -> Option<Self> {
        match (side, account, category) {
            (LineSide::Account, Some(account), _) => Some(Self::Account(account)),
            (LineSide::Category, _, Some(category)) => Some(Self::Category(category)),
            (LineSide::Conversion, ..) => Some(Self::Conversion),
            (LineSide::Holding, ..) => Some(Self::Holding),
            (LineSide::Unsorted, ..) => Some(Self::Unsorted),
            _ => None,
        }
    }

    /// The account, when this side is one.
    #[must_use]
    pub fn account(self) -> Option<Uuid> {
        match self {
            Self::Account(id) => Some(id),
            _ => None,
        }
    }

    /// The category, when this side is one.
    #[must_use]
    pub fn category(self) -> Option<Uuid> {
        match self {
            Self::Category(id) => Some(id),
            _ => None,
        }
    }
}

/// One side of an entry about to be written.
#[derive(Debug, Clone)]
pub struct NewLine {
    /// What this line is attributed to.
    pub side: Side,
    /// The signed amount.
    pub amount: Decimal,
    /// What this line is in.
    pub currency: String,
    /// What this side was for.
    pub note: String,
}

/// An entry about to be written.
#[derive(Debug, Clone, Default)]
pub struct NewEntry {
    /// The day the money moved.
    pub occurred_on: NaiveDate,
    /// What a person would call it.
    pub description: String,
    /// A module's own name for this movement, so a retry does not book twice.
    pub idempotency_key: Option<String>,
    /// Which module posted it.
    pub source: Option<String>,
    /// Kept by that module: changed and taken back only by it, under its key.
    pub kept: bool,
    /// Held rather than posted: a card payment the bank has not posted yet.
    /// Otherwise it is posted the day it happened.
    pub pending: bool,
    /// Who the money went to or came from.
    pub counterparty: Option<CounterpartyChoice>,
    /// Where it happened; found or created.
    pub place: Option<NewPlace>,
    /// The person's labels on it, by name; each found or created.
    pub tags: Vec<String>,
    /// The sides of the movement.
    pub lines: Vec<NewLine>,
    /// Files kept with it from the start - the receipt it was read from -
    /// written in the same transaction, so the entry never exists without the
    /// proof it was made from.
    pub files: Vec<NewFile>,
    /// Record it even when the same entry was recorded a moment ago: the
    /// person was asked and said this is a second one. Ignored for an entry
    /// with an idempotency key, which a retry finds by its key instead.
    pub allow_duplicate: bool,
}

/// A file to keep with an entry being written.
#[derive(Debug, Clone)]
pub struct NewFile {
    /// Its name, as kept ([`crate::attachment::file_name`]).
    pub name: String,
    /// What its bytes were read as ([`crate::attachment::media_type`]).
    pub media_type: String,
    /// The file itself.
    pub content: Vec<u8>,
}

/// How long after an entry the same one is taken for a second press rather
/// than a second purchase.
///
/// A minute: a double tap, a retried request and an impatient second press
/// all land within seconds, while two of the same coffee a minute apart are
/// rare enough that asking costs less than a doubled expense nobody notices.
pub const DUPLICATE_WINDOW_SECONDS: i64 = 60;

/// Refused: the same entry was recorded a moment ago.
///
/// "The same" is the same day, description, counterparty and lines - every
/// account and category moved by the same amounts. A second press of a button
/// sends exactly that; a second purchase almost never does.
#[derive(Debug, thiserror::Error)]
#[error("the same entry was recorded {seconds} seconds ago; if this is a second one, send it again with `allow_duplicate`")]
pub struct PossibleDuplicate {
    /// The entry recorded a moment ago.
    pub entry_id: Uuid,
    /// How long ago.
    pub seconds: i64,
}

/// The counterparty an entry names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CounterpartyChoice {
    /// One the person already has.
    Existing(Uuid),
    /// One named rather than pointed at: found by its tax number, else by the
    /// key of its name, else created with the entry - in the same
    /// transaction, so a refused entry leaves no counterparty behind.
    ///
    /// What the one found lacks it takes from here: a shop typed by hand
    /// gains the tax number its first receipt carries, and one with no usual
    /// category gains this one, so the next entry naming it can leave the
    /// category out. What it already has is never replaced.
    New {
        /// What to call it.
        name: String,
        /// What money spent there is usually for.
        usual_category: Option<Uuid>,
        /// Its tax number, as kept ([`crate::model::tax_id`]).
        tax_id: Option<String>,
    },
}

/// What posting an entry did.
#[derive(Debug)]
pub struct Posted {
    /// The entry, as it is now stored.
    pub entry: Entry,
    /// Whether this call created it, or the idempotency key had been used and
    /// this is the entry from that first call.
    pub created: bool,
}

/// Records a movement, as `by`'s.
///
/// Header and lines go in one transaction, and the balance rule is checked at
/// its commit - the constraint trigger is deferred, so the first line of a
/// two-line entry does not fail on its own. An entry that does not balance is
/// refused here; nothing repairs it, because a repaired entry is one nobody
/// typed.
///
/// # Errors
///
/// Returns an error when the entry does not balance, when it references
/// something that is not this person's, or when the write fails.
pub async fn post_entry(pool: &PgPool, owner_id: Uuid, by: &Actor, new: &NewEntry) -> Result<Posted> {
    // An idempotency key that has already been used is answered from the
    // existing entry without opening a transaction that would only roll back.
    if let Some(key) = &new.idempotency_key
        && let Some(existing) = entry_by_key(pool, owner_id, key).await?
    {
        return Ok(Posted {
            entry: existing,
            created: false,
        });
    }

    let mut transaction = by.begin(pool).await?;

    // An entry a person records is checked against what they recorded a
    // moment ago, and the check has to see every entry committed before it:
    // two presses arrive as two requests at once, and both would find nothing
    // if they looked side by side. So a person's own typed entries take turns
    // - a lock per person, held until this transaction ends.
    let guarded = new.idempotency_key.is_none() && !new.allow_duplicate;
    if guarded {
        sqlx::query("SELECT pg_advisory_xact_lock(hashtext('ledger.typed_entries'), hashtext($1::text))")
            .bind(owner_id)
            .execute(&mut *transaction)
            .await
            .context("waiting for this person's other entries")?;
    }

    // Every account and category named has to be this person's. Checked here
    // rather than trusted from the caller: the gateway says who is calling, and
    // a module posting with a stale id must not reach into someone else's books.
    // The foreign keys alone would not catch it - they point at the table, not
    // at the owner.
    ensure_sides_belong_to(&mut transaction, owner_id, &new.lines).await?;

    let counterparty_id = match &new.counterparty {
        Some(choice) => Some(details::choose_counterparty(&mut transaction, owner_id, choice).await?),
        None => None,
    };
    if guarded && let Some(twin) = recent_twin(&mut transaction, owner_id, new, counterparty_id).await? {
        return Err(twin.into());
    }
    let place_id = match &new.place {
        Some(place) => Some(details::find_or_create_place(&mut transaction, owner_id, place).await?),
        None => None,
    };
    let (status, cleared_on) = if new.pending {
        (EntryStatus::Pending, None)
    } else {
        (EntryStatus::Cleared, Some(new.occurred_on))
    };

    let entry_id: Uuid = sqlx::query_scalar(
        "INSERT INTO entries (owner_id, occurred_on, description, idempotency_key, source, counterparty_id, place_id, status, cleared_on, kept)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) RETURNING id",
    )
    .bind(owner_id)
    .bind(new.occurred_on)
    .bind(&new.description)
    .bind(new.idempotency_key.as_deref())
    .bind(new.source.as_deref())
    .bind(counterparty_id)
    .bind(place_id)
    .bind(status)
    .bind(cleared_on)
    .bind(new.kept)
    .fetch_one(&mut *transaction)
    .await
    .context("creating an entry")?;

    insert_lines(&mut transaction, entry_id, &new.lines).await?;
    details::set_tags(&mut transaction, owner_id, entry_id, &new.tags).await?;
    attachments::keep_with_new_entry(&mut transaction, owner_id, entry_id, &new.files).await?;

    // This is where an unbalanced entry fails: the trigger is deferred, so the
    // rule is applied to the whole entry at once.
    transaction.commit().await.context("recording the entry")?;

    let entry = entry(pool, owner_id, entry_id).await?.context("the entry vanished after being written")?;
    Ok(Posted { entry, created: true })
}

/// The entry recorded within the last minute that is the same as this one, if
/// there is one.
async fn recent_twin(
    transaction: &mut Transaction<'_, Postgres>,
    owner_id: Uuid,
    new: &NewEntry,
    counterparty_id: Option<Uuid>,
) -> Result<Option<PossibleDuplicate>> {
    let candidates: Vec<(Uuid, i64)> = sqlx::query_as(
        "SELECT id, floor(extract(epoch FROM now() - created_at))::bigint
           FROM entries
          WHERE owner_id = $1 AND occurred_on = $2 AND description = $3
            AND counterparty_id IS NOT DISTINCT FROM $4
            AND idempotency_key IS NULL
            AND created_at > now() - make_interval(secs => $5)
          ORDER BY created_at DESC",
    )
    .bind(owner_id)
    .bind(new.occurred_on)
    .bind(&new.description)
    .bind(counterparty_id)
    .bind(DUPLICATE_WINDOW_SECONDS)
    .fetch_all(&mut **transaction)
    .await
    .context("looking for the same entry a moment ago")?;
    if candidates.is_empty() {
        return Ok(None);
    }

    let wanted = movement(new.lines.iter().map(|line| (line.side, line.amount, line.currency.clone())));
    let ids: Vec<Uuid> = candidates.iter().map(|(id, _)| *id).collect();
    let rows: Vec<LineRow> =
        sqlx::query_as("SELECT entry_id, id, side, account_id, category_id, amount, currency, note FROM entry_lines WHERE entry_id = ANY($1)")
            .bind(&ids)
            .fetch_all(&mut **transaction)
            .await
            .context("reading the lines of the entries a moment ago")?;

    for (id, seconds) in candidates {
        let theirs = movement(
            rows.iter()
                .filter(|row| row.0 == id)
                .filter_map(|row| Some((Side::of(row.2, row.3, row.4)?, row.5, row.6.clone()))),
        );
        if theirs == wanted {
            return Ok(Some(PossibleDuplicate { entry_id: id, seconds }));
        }
    }
    Ok(None)
}

/// An entry's lines as what they move, in an order that does not depend on
/// how they were written: two entries moving the same money the same way
/// compare equal whatever order their lines came in, and `45000` equals
/// `45000.000000000000000000`.
fn movement(lines: impl Iterator<Item = (Side, Decimal, String)>) -> Vec<(u8, Option<Uuid>, String, Decimal)> {
    let mut out: Vec<_> = lines
        .map(|(side, amount, currency)| {
            let (rank, id) = match side {
                Side::Account(id) => (0, Some(id)),
                Side::Category(id) => (1, Some(id)),
                Side::Conversion => (2, None),
                Side::Holding => (3, None),
                Side::Unsorted => (4, None),
            };
            (rank, id, currency, amount.normalize())
        })
        .collect();
    out.sort();
    out
}

/// Writes the lines of an entry.
async fn insert_lines(transaction: &mut Transaction<'_, Postgres>, entry_id: Uuid, lines: &[NewLine]) -> Result<()> {
    for line in lines {
        sqlx::query(
            "INSERT INTO entry_lines (entry_id, side, account_id, category_id, amount, currency, note)
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(entry_id)
        .bind(line.side.kind())
        .bind(line.side.account())
        .bind(line.side.category())
        .bind(line.amount)
        .bind(&line.currency)
        .bind(&line.note)
        .execute(&mut **transaction)
        .await
        .context("adding a line to an entry")?;
    }
    Ok(())
}

/// What happens to a field that can be empty, when something is changed.
///
/// Three cases rather than an `Option` of an `Option`: "leave it" and "clear
/// it" are both "nothing new", and a reader of two nested `None`s has to
/// remember which one means which. In a JSON body, a field left out is
/// [`Change::Keep`], `null` is [`Change::Clear`] and a value is
/// [`Change::Set`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Change<T> {
    /// Leave it as it is.
    #[default]
    Keep,
    /// Make it empty.
    Clear,
    /// Make it this.
    Set(T),
}

impl<T> Change<T> {
    /// The same change, of a value turned into another.
    ///
    /// # Errors
    ///
    /// Returns whatever turning the value returns.
    pub fn try_map<U, E>(self, turn: impl FnOnce(T) -> Result<U, E>) -> Result<Change<U>, E> {
        Ok(match self {
            Self::Keep => Change::Keep,
            Self::Clear => Change::Clear,
            Self::Set(value) => Change::Set(turn(value)?),
        })
    }

    /// Whether anything is to change.
    #[must_use]
    pub fn changes(&self) -> bool {
        !matches!(self, Self::Keep)
    }

    /// The value it becomes; `None` when it is cleared or kept.
    #[must_use]
    pub fn value(self) -> Option<T> {
        match self {
            Self::Set(value) => Some(value),
            Self::Keep | Self::Clear => None,
        }
    }
}

impl<'de, T: serde::Deserialize<'de>> serde::Deserialize<'de> for Change<T> {
    /// Called only for a field that was sent - one left out never reaches
    /// here and is the `#[serde(default)]`, [`Change::Keep`].
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(match Option::<T>::deserialize(deserializer)? {
            Some(value) => Self::Set(value),
            None => Self::Clear,
        })
    }
}

/// What changes about an entry other than its lines.
#[derive(Debug, Clone, Default)]
pub struct EntryChanges {
    /// The day the money moved.
    pub occurred_on: Option<NaiveDate>,
    /// What a person would call it.
    pub description: Option<String>,
    /// Who the money went to or came from.
    pub counterparty: Change<CounterpartyChoice>,
    /// Where it happened.
    pub place: Change<NewPlace>,
    /// The labels, replacing the ones it had.
    pub tags: Option<Vec<String>>,
}

/// Changes what an entry says about itself, leaving its lines as they are.
///
/// Returns `None` when there is no such entry of this person's.
///
/// # Errors
///
/// Returns an error when a change breaks a rule of the schema - a day moved to
/// after the one the bank posted it on - or when a write fails.
pub async fn change_entry(pool: &PgPool, owner_id: Uuid, by: &Actor, id: Uuid, changes: &EntryChanges) -> Result<Option<Entry>> {
    let mut transaction = by.begin(pool).await?;

    let exists: Option<Uuid> = sqlx::query_scalar("SELECT id FROM entries WHERE owner_id = $1 AND id = $2 FOR UPDATE")
        .bind(owner_id)
        .bind(id)
        .fetch_optional(&mut *transaction)
        .await
        .context("finding the entry")?;
    if exists.is_none() {
        return Ok(None);
    }
    // Its day and what it is called are the module's when one keeps it, and
    // the schema refuses anyone else; who it was with, where and its labels
    // are the person's either way.

    if let Some(occurred_on) = changes.occurred_on {
        // A posted entry moves with its posting day when that was the same
        // day: it was posted when it happened, and still is.
        sqlx::query(
            "UPDATE entries SET cleared_on = CASE WHEN cleared_on = occurred_on THEN $3 ELSE cleared_on END, occurred_on = $3, updated_at = now()
              WHERE owner_id = $1 AND id = $2",
        )
        .bind(owner_id)
        .bind(id)
        .bind(occurred_on)
        .execute(&mut *transaction)
        .await
        .context("moving the entry to another day")?;
    }
    if let Some(description) = &changes.description {
        sqlx::query("UPDATE entries SET description = $3, updated_at = now() WHERE owner_id = $1 AND id = $2")
            .bind(owner_id)
            .bind(id)
            .bind(description)
            .execute(&mut *transaction)
            .await
            .context("describing the entry")?;
    }
    if changes.counterparty.changes() {
        let counterparty_id = match &changes.counterparty {
            Change::Set(choice) => Some(details::choose_counterparty(&mut transaction, owner_id, choice).await?),
            Change::Keep | Change::Clear => None,
        };
        sqlx::query("UPDATE entries SET counterparty_id = $3, updated_at = now() WHERE owner_id = $1 AND id = $2")
            .bind(owner_id)
            .bind(id)
            .bind(counterparty_id)
            .execute(&mut *transaction)
            .await
            .context("naming who the entry was with")?;
    }
    if changes.place.changes() {
        let place_id = match &changes.place {
            Change::Set(place) => Some(details::find_or_create_place(&mut transaction, owner_id, place).await?),
            Change::Keep | Change::Clear => None,
        };
        sqlx::query("UPDATE entries SET place_id = $3, updated_at = now() WHERE owner_id = $1 AND id = $2")
            .bind(owner_id)
            .bind(id)
            .bind(place_id)
            .execute(&mut *transaction)
            .await
            .context("placing the entry")?;
    }
    if let Some(tags) = &changes.tags {
        sqlx::query("DELETE FROM entry_tags WHERE owner_id = $1 AND entry_id = $2")
            .bind(owner_id)
            .bind(id)
            .execute(&mut *transaction)
            .await
            .context("taking the entry's tags off")?;
        details::set_tags(&mut transaction, owner_id, id, tags).await?;
    }

    transaction.commit().await.context("changing the entry")?;
    entry(pool, owner_id, id).await
}

/// What clearing a held entry found.
#[derive(Debug)]
pub enum Cleared {
    /// It is posted now.
    Now(Box<Entry>),
    /// It had been posted already, on this day.
    Already(NaiveDate),
    /// There is no such entry of this person's.
    Missing,
}

/// Posts a held entry: the bank has taken the money, on `on`.
///
/// `lines`, when given, replace the entry's lines in the same transaction -
/// a hold that posted for a different amount is posted as what it actually
/// was, and the balance rule is checked against the new lines at commit.
///
/// # Errors
///
/// Returns an error when the new lines do not balance or name something that
/// is not this person's, when `on` is before the day it happened, or when a
/// write fails.
pub async fn clear_entry(pool: &PgPool, owner_id: Uuid, by: &Actor, id: Uuid, on: NaiveDate, lines: Option<&[NewLine]>) -> Result<Cleared> {
    let mut transaction = by.begin(pool).await?;

    let found: Option<(EntryStatus, Option<NaiveDate>)> = sqlx::query_as("SELECT status, cleared_on FROM entries WHERE owner_id = $1 AND id = $2 FOR UPDATE")
        .bind(owner_id)
        .bind(id)
        .fetch_optional(&mut *transaction)
        .await
        .context("finding the entry")?;
    match found {
        None => return Ok(Cleared::Missing),
        Some((EntryStatus::Cleared, Some(day))) => return Ok(Cleared::Already(day)),
        Some(_) => {}
    }

    if let Some(lines) = lines {
        ensure_sides_belong_to(&mut transaction, owner_id, lines).await?;
        sqlx::query("DELETE FROM entry_lines WHERE entry_id = $1")
            .bind(id)
            .execute(&mut *transaction)
            .await
            .context("taking the held lines off")?;
        insert_lines(&mut transaction, id, lines).await?;
    }

    sqlx::query("UPDATE entries SET status = 'cleared', cleared_on = $3, updated_at = now() WHERE owner_id = $1 AND id = $2")
        .bind(owner_id)
        .bind(id)
        .bind(on)
        .execute(&mut *transaction)
        .await
        .context("posting the entry")?;

    transaction.commit().await.context("posting the entry")?;
    Ok(entry(pool, owner_id, id).await?.map_or(Cleared::Missing, |entry| Cleared::Now(Box::new(entry))))
}

/// Refuses lines pointing at something that is not this person's.
pub(crate) async fn ensure_sides_belong_to(transaction: &mut Transaction<'_, Postgres>, owner_id: Uuid, lines: &[NewLine]) -> Result<()> {
    let accounts: Vec<Uuid> = lines.iter().filter_map(|line| line.side.account()).collect();
    let categories: Vec<Uuid> = lines.iter().filter_map(|line| line.side.category()).collect();

    // One query per kind rather than one per line: an entry can have many
    // lines, and a round trip each would make a split receipt slow for no
    // reason.
    let accounts = dedup(&accounts);
    let found: i64 = sqlx::query_scalar("SELECT count(*) FROM accounts WHERE owner_id = $1 AND id = ANY($2)")
        .bind(owner_id)
        .bind(&accounts)
        .fetch_one(&mut **transaction)
        .await
        .context("checking the accounts an entry names")?;
    anyhow::ensure!(
        usize::try_from(found).unwrap_or(0) == accounts.len(),
        "an entry names an account that does not exist"
    );

    let categories = dedup(&categories);
    let found: i64 = sqlx::query_scalar("SELECT count(*) FROM categories WHERE owner_id = $1 AND id = ANY($2)")
        .bind(owner_id)
        .bind(&categories)
        .fetch_one(&mut **transaction)
        .await
        .context("checking the categories an entry names")?;
    anyhow::ensure!(
        usize::try_from(found).unwrap_or(0) == categories.len(),
        "an entry names a category that does not exist"
    );

    Ok(())
}

/// The distinct ids in a list.
fn dedup(ids: &[Uuid]) -> Vec<Uuid> {
    let mut out = ids.to_vec();
    out.sort_unstable();
    out.dedup();
    out
}

/// One entry with its lines, if it is this person's.
///
/// # Errors
///
/// Returns an error when the query fails.
pub async fn entry(pool: &PgPool, owner_id: Uuid, id: Uuid) -> Result<Option<Entry>> {
    let header: Option<Header> = sqlx::query_as(concat!(header_select!(), " WHERE e.owner_id = $1 AND e.id = $2"))
        .bind(owner_id)
        .bind(id)
        .fetch_optional(pool)
        .await
        .context("reading an entry")?;
    let Some(header) = header else {
        return Ok(None);
    };

    let mut lines = lines_of(pool, &[header.id]).await?;
    Ok(Some(header.with_lines(&mut lines)))
}

/// An entry's header as it comes back.
#[derive(sqlx::FromRow)]
struct Header {
    id: Uuid,
    occurred_on: NaiveDate,
    status: EntryStatus,
    cleared_on: Option<NaiveDate>,
    description: String,
    source: Option<String>,
    kept: bool,
    counterparty_id: Option<Uuid>,
    counterparty_name: Option<String>,
    place_id: Option<Uuid>,
    country: Option<String>,
    city: Option<String>,
    tags: Vec<String>,
    attachments: Json<Vec<Attachment>>,
}

impl Header {
    /// The entry, with its lines taken from those read for a page.
    fn with_lines(self, lines: &mut HashMap<Uuid, Vec<Line>>) -> Entry {
        Entry {
            id: self.id,
            occurred_on: self.occurred_on,
            status: self.status,
            cleared_on: self.cleared_on,
            description: self.description,
            source: self.source,
            kept: self.kept,
            counterparty: self.counterparty_id.zip(self.counterparty_name).map(|(id, name)| CounterpartyRef { id, name }),
            place: self.place_id.zip(self.country).map(|(id, country)| Place { id, country, city: self.city }),
            tags: self.tags,
            lines: lines.remove(&self.id).unwrap_or_default(),
            attachments: self.attachments.0,
        }
    }
}

/// The entry an idempotency key already produced, if any.
async fn entry_by_key(pool: &PgPool, owner_id: Uuid, key: &str) -> Result<Option<Entry>> {
    let Some(id): Option<Uuid> = sqlx::query_scalar("SELECT id FROM entries WHERE owner_id = $1 AND idempotency_key = $2")
        .bind(owner_id)
        .bind(key)
        .fetch_optional(pool)
        .await
        .context("looking up an idempotency key")?
    else {
        return Ok(None);
    };

    entry(pool, owner_id, id).await
}

/// Which entries to read.
#[derive(Debug, Clone, Default)]
pub struct EntryFilter {
    /// Only entries on or after this day.
    pub from: Option<NaiveDate>,
    /// Only entries on or before this day.
    pub to: Option<NaiveDate>,
    /// Only entries with a line touching this account.
    pub account_id: Option<Uuid>,
    /// Only entries with a line attributed to this category.
    pub category_id: Option<Uuid>,
    /// Only entries carrying this tag, by name in any case.
    pub tag: Option<String>,
    /// Only entries with this counterparty.
    pub counterparty_id: Option<Uuid>,
    /// Only entries at this place.
    pub place_id: Option<Uuid>,
    /// Only entries in this state.
    pub status: Option<EntryStatus>,
    /// Only drafts - entries with money not yet sorted - when true; only
    /// sorted ones when false.
    pub unsorted: Option<bool>,
    /// How many to return.
    pub limit: i64,
    /// How many to skip.
    pub offset: i64,
}

/// Entries matching a filter, newest first.
///
/// # Errors
///
/// Returns an error when the query fails.
pub async fn entries(pool: &PgPool, owner_id: Uuid, filter: &EntryFilter) -> Result<Vec<Entry>> {
    // The headers are selected first and their lines fetched in one further
    // query: a join would repeat each header once per line and the pagination
    // would then count lines rather than entries, which is not what a page of
    // entries means.
    let headers: Vec<Header> = sqlx::query_as(concat!(
        header_select!(),
        " WHERE e.owner_id = $1
            AND ($2::date IS NULL OR e.occurred_on >= $2)
            AND ($3::date IS NULL OR e.occurred_on <= $3)
            AND ($4::uuid IS NULL OR EXISTS (SELECT 1 FROM entry_lines l WHERE l.entry_id = e.id AND l.account_id = $4))
            AND ($5::uuid IS NULL OR EXISTS (SELECT 1 FROM entry_lines l WHERE l.entry_id = e.id AND l.category_id = $5))
            AND ($6::text IS NULL OR EXISTS (SELECT 1 FROM entry_tags et JOIN tags t ON t.id = et.tag_id
                                              WHERE et.entry_id = e.id AND lower(t.name) = lower($6)))
            AND ($7::uuid IS NULL OR e.counterparty_id = $7)
            AND ($8::uuid IS NULL OR e.place_id = $8)
            AND ($9::entry_status IS NULL OR e.status = $9)
            AND ($12::boolean IS NULL
                 OR $12 = EXISTS (SELECT 1 FROM entry_lines l WHERE l.entry_id = e.id AND l.side = 'unsorted'))
          ORDER BY e.occurred_on DESC, e.created_at DESC, e.id DESC
          LIMIT $10 OFFSET $11"
    ))
    .bind(owner_id)
    .bind(filter.from)
    .bind(filter.to)
    .bind(filter.account_id)
    .bind(filter.category_id)
    .bind(filter.tag.as_deref())
    .bind(filter.counterparty_id)
    .bind(filter.place_id)
    .bind(filter.status)
    .bind(filter.limit)
    .bind(filter.offset)
    .bind(filter.unsorted)
    .fetch_all(pool)
    .await
    .context("listing entries")?;

    let ids: Vec<Uuid> = headers.iter().map(|header| header.id).collect();
    let mut lines = lines_of(pool, &ids).await?;

    Ok(headers.into_iter().map(|header| header.with_lines(&mut lines)).collect())
}

/// How many drafts a person has: entries with money not yet sorted.
///
/// # Errors
///
/// Returns an error when the query fails.
pub async fn unsorted_count(pool: &PgPool, owner_id: Uuid) -> Result<i64> {
    sqlx::query_scalar(
        "SELECT count(DISTINCT l.entry_id) FROM entry_lines l JOIN entries e ON e.id = l.entry_id
          WHERE l.side = 'unsorted' AND e.owner_id = $1",
    )
    .bind(owner_id)
    .fetch_one(pool)
    .await
    .context("counting the drafts")
}

/// A row of `entry_lines` as it comes back: the entry it belongs to, then the
/// line's own columns in the order they are selected.
type LineRow = (Uuid, Uuid, LineSide, Option<Uuid>, Option<Uuid>, Decimal, String, String);

/// Every line of the entries named, grouped by the entry it belongs to.
///
/// One query for the whole page rather than one per entry: a page of fifty
/// entries is one round trip, not fifty-one.
async fn lines_of(pool: &PgPool, entry_ids: &[Uuid]) -> Result<HashMap<Uuid, Vec<Line>>> {
    if entry_ids.is_empty() {
        return Ok(HashMap::new());
    }

    // Ordered by amount so the money leaving comes before the money arriving,
    // which is how a person reads an entry; `id` breaks the tie, because a
    // split with two equal parts must not shuffle between reads.
    let rows: Vec<LineRow> = sqlx::query_as(
        "SELECT entry_id, id, side, account_id, category_id, amount, currency, note
           FROM entry_lines WHERE entry_id = ANY($1)
          ORDER BY entry_id, amount, id",
    )
    .bind(entry_ids)
    .fetch_all(pool)
    .await
    .context("reading the lines of an entry")?;

    let mut grouped: HashMap<Uuid, Vec<Line>> = HashMap::new();
    for row in rows {
        grouped.entry(row.0).or_default().push(Line {
            id: row.1,
            side: row.2,
            account_id: row.3,
            category_id: row.4,
            amount: row.5,
            currency: row.6,
            note: row.7,
        });
    }
    Ok(grouped)
}

/// Deletes an entry and its lines, to the trash.
///
/// Really deleted: its lines leave every balance, total and list at once, and
/// none of them needs to know there is a trash. What it was is the last thing
/// its history remembers, and [`restore_entry`] writes that back - with its
/// files, which wait for it.
///
/// # Errors
///
/// Returns an error when the delete fails.
pub async fn delete_entry(pool: &PgPool, owner_id: Uuid, by: &Actor, id: Uuid) -> Result<bool> {
    // An entry a module keeps is refused by the schema, which names the
    // module.
    let mut transaction = by.begin(pool).await?;
    let deleted = sqlx::query("DELETE FROM entries WHERE owner_id = $1 AND id = $2")
        .bind(owner_id)
        .bind(id)
        .execute(&mut *transaction)
        .await
        .context("deleting an entry")?;
    transaction.commit().await.context("deleting an entry")?;
    Ok(deleted.rows_affected() > 0)
}

/// Refused: the entry is kept by a module, and only that module changes it.
#[derive(Debug, thiserror::Error)]
#[error("this entry is kept by {module}; change it there")]
pub struct KeptEntry {
    /// The module keeping it.
    pub module: String,
}

/// Refused: the entry under this key was not kept by the module asking.
#[derive(Debug, thiserror::Error)]
#[error("the entry posted under `{key}` is not kept by {module}, so {module} cannot change it")]
pub struct NotKeptBy {
    /// The module that asked.
    pub module: String,
    /// The key it asked by.
    pub key: String,
}

/// What a module says its kept entry is now: everything a trade decides.
#[derive(Debug, Clone)]
pub struct Restated {
    /// The day the money moved.
    pub occurred_on: NaiveDate,
    /// What a person would call it.
    pub description: String,
    /// The sides of the movement, replacing the ones it had.
    pub lines: Vec<NewLine>,
}

/// The kept entry a module posted under `key`, locked for the rest of the
/// transaction; `None` when there is none.
async fn kept_for_update(transaction: &mut Transaction<'_, Postgres>, owner_id: Uuid, module: &str, key: &str) -> Result<Option<Uuid>> {
    let found: Option<(Uuid, bool, Option<String>)> =
        sqlx::query_as("SELECT id, kept, source FROM entries WHERE owner_id = $1 AND idempotency_key = $2 FOR UPDATE")
            .bind(owner_id)
            .bind(key)
            .fetch_optional(&mut **transaction)
            .await
            .context("finding the entry by its key")?;
    match found {
        None => Ok(None),
        Some((id, true, Some(source))) if source == module => Ok(Some(id)),
        Some(_) => Err(NotKeptBy {
            module: module.to_owned(),
            key: key.to_owned(),
        }
        .into()),
    }
}

/// Restates an entry a module keeps: its day, its description and its lines,
/// as the module now says they are. What a person added to it - tags, who it
/// was with, where, its files - stays.
///
/// Returns `None` when the module has no entry under that key.
///
/// # Errors
///
/// Returns [`NotKeptBy`] when the entry under the key is not this module's to
/// change, or an error when the new lines do not balance or name something
/// that is not this person's.
pub async fn restate_kept_entry(pool: &PgPool, owner_id: Uuid, module: &str, key: &str, restated: &Restated) -> Result<Option<Entry>> {
    let mut transaction = Actor::module(Some(module)).begin(pool).await?;
    let Some(id) = kept_for_update(&mut transaction, owner_id, module, key).await? else {
        return Ok(None);
    };
    ensure_sides_belong_to(&mut transaction, owner_id, &restated.lines).await?;

    // Posted the day it happened, as a module's entry always is: it moves
    // with its day.
    sqlx::query(
        "UPDATE entries SET cleared_on = CASE WHEN cleared_on = occurred_on THEN $3 ELSE cleared_on END,
                            occurred_on = $3, description = $4, updated_at = now()
          WHERE owner_id = $1 AND id = $2",
    )
    .bind(owner_id)
    .bind(id)
    .bind(restated.occurred_on)
    .bind(&restated.description)
    .execute(&mut *transaction)
    .await
    .context("restating the entry")?;
    sqlx::query("DELETE FROM entry_lines WHERE entry_id = $1")
        .bind(id)
        .execute(&mut *transaction)
        .await
        .context("taking the entry's lines off")?;
    insert_lines(&mut transaction, id, &restated.lines).await?;

    transaction.commit().await.context("restating the entry")?;
    entry(pool, owner_id, id).await
}

/// Takes back an entry a module keeps: the movement it recorded did not
/// happen after all - the trade was deleted.
///
/// Deleted as an entry a person deletes is, so its history remembers it and
/// who took it back; the trash leaves it out, because only the module could
/// bring it back. `false` when the module has no entry under that key - taken
/// back already, which a retry is.
///
/// # Errors
///
/// Returns [`NotKeptBy`] when the entry under the key is not this module's,
/// or an error when the delete fails.
pub async fn withdraw_kept_entry(pool: &PgPool, owner_id: Uuid, module: &str, key: &str) -> Result<bool> {
    let mut transaction = Actor::module(Some(module)).begin(pool).await?;
    let Some(id) = kept_for_update(&mut transaction, owner_id, module, key).await? else {
        return Ok(false);
    };
    sqlx::query("DELETE FROM entries WHERE owner_id = $1 AND id = $2")
        .bind(owner_id)
        .bind(id)
        .execute(&mut *transaction)
        .await
        .context("taking the entry back")?;
    transaction.commit().await.context("taking the entry back")?;
    Ok(true)
}

/// What every account held at the end of a day.
///
/// Opening balance plus every line the bank had posted by the end of that day,
/// and what of it was available - less the money that had left and was still
/// held. Computed, never stored: a balance kept beside the lines is a second
/// copy of the same truth, and the day they disagree there is no way to tell
/// which is right.
///
/// "Held on the day" is read from the dates rather than the state: an entry
/// posted on the 30th was held on the 29th, so a balance as of the 29th reads
/// the same before and after it posted.
///
/// # Errors
///
/// Returns an error when the query fails.
pub async fn balances(pool: &PgPool, owner_id: Uuid, as_of: NaiveDate) -> Result<Vec<Balance>> {
    type Row = (Uuid, String, String, Decimal, Decimal, Option<NaiveDate>, Option<Decimal>, Option<Decimal>);
    // The latest reconciliation on or before the day comes with each balance,
    // and with it the books' balance at the end of the day it was read - what
    // it is compared with, so a mark is never shown for books that have moved
    // since.
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT a.id, a.name, a.currency,
                a.opening_balance + COALESCE(SUM(l.amount) FILTER (WHERE e.cleared_on <= $2), 0),
                a.opening_balance + COALESCE(SUM(l.amount) FILTER (
                    WHERE e.cleared_on <= $2
                       OR (l.amount < 0 AND e.occurred_on <= $2 AND (e.cleared_on IS NULL OR e.cleared_on > $2))
                ), 0),
                r.on_date, r.balance,
                a.opening_balance + COALESCE(SUM(l.amount) FILTER (WHERE e.cleared_on <= r.on_date), 0)
           FROM accounts a
           LEFT JOIN entry_lines l ON l.account_id = a.id
           LEFT JOIN entries e ON e.id = l.entry_id
           LEFT JOIN LATERAL (
                SELECT rc.on_date, rc.balance FROM reconciliations rc
                 WHERE rc.account_id = a.id AND rc.on_date <= $2
                 ORDER BY rc.on_date DESC, rc.created_at DESC
                 LIMIT 1
           ) r ON true
          WHERE a.owner_id = $1
          GROUP BY a.id, a.name, a.currency, a.opening_balance, r.on_date, r.balance
          ORDER BY a.position, lower(a.name), a.id",
    )
    .bind(owner_id)
    .bind(as_of)
    .fetch_all(pool)
    .await
    .context("reading balances")?;

    Ok(rows
        .into_iter()
        .map(|row| Balance {
            account_id: row.0,
            name: row.1,
            currency: row.2,
            amount: row.3,
            available: row.4,
            converted: None,
            converted_available: None,
            rate_used: None,
            reconciled: match (row.5, row.6, row.7) {
                (Some(on), Some(balance), Some(books)) => Some(Reconciled {
                    on,
                    balance,
                    off_by: (books - balance).normalize(),
                }),
                _ => None,
            },
        })
        .collect())
}

/// Records what one currency was worth in another on a day, replacing whatever
/// was recorded for that day before.
///
/// For a rate a person states: they are correcting the day, and what they typed
/// is what they mean. A source's rates go through [`record_observed_rates`],
/// which never replaces anything.
///
/// # Errors
///
/// Returns an error when the write fails.
pub async fn record_rate(pool: &PgPool, base: &str, quote: &str, on_date: NaiveDate, rate: Decimal, source: &str) -> Result<()> {
    sqlx::query(
        "INSERT INTO exchange_rates (base_currency, quote_currency, on_date, rate, source) VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT (base_currency, quote_currency, on_date) DO UPDATE SET rate = EXCLUDED.rate, source = EXCLUDED.source",
    )
    .bind(base)
    .bind(quote)
    .bind(on_date)
    .bind(rate)
    .bind(source)
    .execute(pool)
    .await
    .context("recording an exchange rate")?;
    Ok(())
}

/// A rate a source published for a day.
#[derive(Debug, Clone)]
pub struct ObservedRate {
    /// The currency being priced.
    pub base: String,
    /// The currency it is priced in.
    pub quote: String,
    /// The day the source set it for.
    pub on_date: NaiveDate,
    /// How many of `quote` one `base` buys.
    pub rate: Decimal,
}

/// Records the rates a source published, keeping any already recorded.
///
/// Never replaces: a rate that valued a past entry must not change when a
/// source revises its history, and a rate a person typed for a day outranks
/// whatever a source says about it. Returns how many were new.
///
/// # Errors
///
/// Returns an error when the write fails.
pub async fn record_observed_rates(pool: &PgPool, source: &str, rates: &[ObservedRate]) -> Result<u64> {
    // One statement for the lot: a market handing on every day its crypto
    // closed at sends thousands, and a round trip each is minutes on a Pi.
    // A pair and day sent twice in one call is kept once, as the first.
    let mut seen = std::collections::HashSet::new();
    let mut bases = Vec::with_capacity(rates.len());
    let mut quotes = Vec::with_capacity(rates.len());
    let mut days = Vec::with_capacity(rates.len());
    let mut values = Vec::with_capacity(rates.len());
    for rate in rates {
        if seen.insert((rate.base.as_str(), rate.quote.as_str(), rate.on_date)) {
            bases.push(rate.base.as_str());
            quotes.push(rate.quote.as_str());
            days.push(rate.on_date);
            values.push(rate.rate);
        }
    }
    let recorded = sqlx::query(
        "INSERT INTO exchange_rates (base_currency, quote_currency, on_date, rate, source)
         SELECT base, quote, on_date, rate, $5 FROM unnest($1::text[], $2::text[], $3::date[], $4::numeric[]) AS r(base, quote, on_date, rate)
         ON CONFLICT (base_currency, quote_currency, on_date) DO NOTHING",
    )
    .bind(&bases)
    .bind(&quotes)
    .bind(&days)
    .bind(&values)
    .bind(source)
    .execute(pool)
    .await
    .context("recording a source's exchange rates")?
    .rows_affected();
    Ok(recorded)
}

/// The rate in force on a day, with its age.
///
/// # Errors
///
/// Returns an error when the query fails.
pub async fn rate_in_force(pool: &PgPool, base: &str, quote: &str, on_date: NaiveDate) -> Result<Option<RateInForce>> {
    Ok(rate_at(pool, base, quote, on_date).await?.map(|rate| RateInForce::new(rate, on_date)))
}

/// The rate to use for a day: the newest one not after it.
///
/// "As of", like a price: Sunday's conversion uses Friday's rate, because that
/// is the last thing anyone observed. A rate from *after* the day would be
/// answering a different question.
///
/// The pair may be answered three ways - as recorded, recorded the other way
/// round and inverted, or through a third currency both have a rate with. The
/// freshest answer wins, and on the same day a stated rate beats a derived one.
/// That is what lets a guarani be priced in roubles when one central bank
/// publishes guaranies per dollar and another roubles per dollar, and neither
/// publishes the pair.
///
/// # Errors
///
/// Returns an error when the query fails.
pub async fn rate_at(pool: &PgPool, base: &str, quote: &str, on_date: NaiveDate) -> Result<Option<ExchangeRate>> {
    if base.eq_ignore_ascii_case(quote) {
        // A currency in itself is one, and storing that row for every currency
        // would be a table of tautologies to keep up to date.
        return Ok(Some(ExchangeRate {
            base_currency: base.to_owned(),
            quote_currency: quote.to_owned(),
            on_date,
            rate: Decimal::ONE,
            source: "identity".to_owned(),
        }));
    }

    // The newest rate of every pair touching either currency, in one query -
    // everything any of the three answers could be built from.
    let known: Vec<ExchangeRate> = sqlx::query_as(
        "SELECT DISTINCT ON (base_currency, quote_currency) base_currency, quote_currency, on_date, rate, source
           FROM exchange_rates
          WHERE (base_currency IN ($1, $2) OR quote_currency IN ($1, $2)) AND on_date <= $3
          ORDER BY base_currency, quote_currency, on_date DESC",
    )
    .bind(base)
    .bind(quote)
    .bind(on_date)
    .fetch_all(pool)
    .await
    .context("reading exchange rates")?;

    Ok(best_rate(&known, base, quote))
}

/// Every rate that could answer for a set of currencies into one, on any day
/// of a window - loaded once, for converting a year of lines at the rate of
/// each one's day without a query per day.
///
/// Answers exactly as [`rate_at`] would on each day: the newest rate not after
/// it, as stated, inverted or through a third currency.
#[derive(Debug, Default)]
pub struct RateBook {
    /// Each pair's rates, oldest first.
    pairs: HashMap<(String, String), Vec<ExchangeRate>>,
}

impl RateBook {
    /// The rates touching `currencies` or `into` on the days `from` to `to`,
    /// and the newest of each pair before `from`.
    ///
    /// # Errors
    ///
    /// Returns an error when the query fails.
    pub async fn load(pool: &PgPool, currencies: &[String], into: &str, from: NaiveDate, to: NaiveDate) -> Result<Self> {
        let mut touching: Vec<String> = currencies.to_vec();
        touching.push(into.to_owned());
        touching.sort_unstable();
        touching.dedup();
        let rows: Vec<ExchangeRate> = sqlx::query_as(
            "(SELECT base_currency, quote_currency, on_date, rate, source FROM exchange_rates
               WHERE (base_currency = ANY($1) OR quote_currency = ANY($1)) AND on_date BETWEEN $2 AND $3)
             UNION ALL
             (SELECT DISTINCT ON (base_currency, quote_currency) base_currency, quote_currency, on_date, rate, source
                FROM exchange_rates
               WHERE (base_currency = ANY($1) OR quote_currency = ANY($1)) AND on_date < $2
               ORDER BY base_currency, quote_currency, on_date DESC)",
        )
        .bind(&touching)
        .bind(from)
        .bind(to)
        .fetch_all(pool)
        .await
        .context("reading exchange rates for a window")?;

        let mut pairs: HashMap<(String, String), Vec<ExchangeRate>> = HashMap::new();
        for rate in rows {
            pairs.entry((rate.base_currency.clone(), rate.quote_currency.clone())).or_default().push(rate);
        }
        for rates in pairs.values_mut() {
            rates.sort_by_key(|rate| rate.on_date);
        }
        Ok(Self { pairs })
    }

    /// The rate for `base` into `quote` in force on `on`, with its age.
    #[must_use]
    pub fn rate(&self, base: &str, quote: &str, on: NaiveDate) -> Option<RateInForce> {
        if base.eq_ignore_ascii_case(quote) {
            return Some(RateInForce::new(
                ExchangeRate {
                    base_currency: base.to_owned(),
                    quote_currency: quote.to_owned(),
                    on_date: on,
                    rate: Decimal::ONE,
                    source: "identity".to_owned(),
                },
                on,
            ));
        }
        // What `rate_at` reads for the day: the newest rate of every pair
        // touching either currency, not after it.
        let known: Vec<ExchangeRate> = self
            .pairs
            .iter()
            .filter(|((from, to), _)| [from.as_str(), to.as_str()].iter().any(|currency| *currency == base || *currency == quote))
            .filter_map(|(_, rates)| {
                let upto = rates.partition_point(|rate| rate.on_date <= on);
                upto.checked_sub(1).and_then(|last| rates.get(last)).cloned()
            })
            .collect();
        best_rate(&known, base, quote).map(|rate| RateInForce::new(rate, on))
    }
}

/// Picks the answer for `base` into `quote` out of the rates known.
///
/// Separate from the query so the choice can be tested without a database.
fn best_rate(known: &[ExchangeRate], base: &str, quote: &str) -> Option<ExchangeRate> {
    // The pair itself first, as stated or inverted; then through a third
    // currency. Ranked by date, and by that order on the same date.
    let mut candidates: Vec<(NaiveDate, u8, ExchangeRate)> = Vec::new();
    if let Some(pair) = leg(known, base, quote) {
        candidates.push((pair.on_date, 2, pair));
    }

    // Every currency with a rate to `base` and a rate to `quote`, either way
    // round. USD first among equals: it is what both central banks this ledger
    // reads publish against, so it is the pivot a person would check by hand.
    let mut pivots: Vec<&str> = known
        .iter()
        .flat_map(|rate| [rate.base_currency.as_str(), rate.quote_currency.as_str()])
        .filter(|currency| *currency != base && *currency != quote)
        .collect();
    pivots.sort_unstable_by_key(|currency| (*currency != "USD", *currency));
    pivots.dedup();
    for pivot in pivots.into_iter().rev() {
        if let (Some(first), Some(second)) = (leg(known, base, pivot), leg(known, pivot, quote))
            && let Some(rate) = first.rate.checked_mul(second.rate)
        {
            let on_date = first.on_date.min(second.on_date);
            candidates.push((
                on_date,
                1,
                ExchangeRate {
                    base_currency: base.to_owned(),
                    quote_currency: quote.to_owned(),
                    on_date,
                    rate,
                    source: format!("{} via {pivot}", joined_sources(&first.source, &second.source)),
                },
            ));
        }
    }

    // Newest wins; on the same day the pair itself beats a cross, and among
    // crosses USD does - it was pushed last, and `max_by_key` keeps the last
    // of equal keys.
    candidates.into_iter().max_by_key(|(date, rank, _)| (*date, *rank)).map(|(_, _, rate)| rate)
}

/// The rate from `from` into `to` among those known, as stated or inverted.
fn leg(known: &[ExchangeRate], from: &str, to: &str) -> Option<ExchangeRate> {
    let stated = known.iter().find(|rate| rate.base_currency == from && rate.quote_currency == to);
    let inverted = known.iter().find(|rate| rate.base_currency == to && rate.quote_currency == from);
    match (stated, inverted) {
        (Some(stated), Some(inverted)) if inverted.on_date > stated.on_date => Some(invert(inverted)),
        (Some(stated), _) => Some(stated.clone()),
        (None, Some(inverted)) => Some(invert(inverted)),
        (None, None) => None,
    }
}

/// A rate read the other way round.
///
/// Recording PYG->USD does not oblige anyone to also record USD->PYG: they are
/// the same fact said twice, and two rows that must agree are two rows that can
/// disagree. `Decimal::ONE / rate` keeps twenty-odd significant digits, which is
/// more than any rate is quoted to.
fn invert(rate: &ExchangeRate) -> ExchangeRate {
    ExchangeRate {
        base_currency: rate.quote_currency.clone(),
        quote_currency: rate.base_currency.clone(),
        on_date: rate.on_date,
        rate: Decimal::ONE / rate.rate,
        source: rate.source.clone(),
    }
}

/// Two sources named once each: `bcp` and `bcp` is `bcp`, not `bcp+bcp`.
fn joined_sources(first: &str, second: &str) -> String {
    if first == second { first.to_owned() } else { format!("{first}+{second}") }
}

/// Every rate recorded for a pair, newest first.
///
/// # Errors
///
/// Returns an error when the query fails.
pub async fn rates(pool: &PgPool, base: &str, quote: &str, limit: i64) -> Result<Vec<ExchangeRate>> {
    sqlx::query_as(
        "SELECT base_currency, quote_currency, on_date, rate, source FROM exchange_rates
          WHERE base_currency = $1 AND quote_currency = $2
          ORDER BY on_date DESC LIMIT $3",
    )
    .bind(base)
    .bind(quote)
    .bind(limit)
    .fetch_all(pool)
    .await
    .context("listing exchange rates")
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use chrono::NaiveDate;
    use rust_decimal::Decimal;

    use super::best_rate;
    use crate::model::ExchangeRate;

    fn rate(base: &str, quote: &str, on: u32, value: &str, source: &str) -> ExchangeRate {
        ExchangeRate {
            base_currency: base.to_owned(),
            quote_currency: quote.to_owned(),
            on_date: NaiveDate::from_ymd_opt(2026, 9, on).expect("a date"),
            rate: Decimal::from_str(value).expect("a decimal"),
            source: source.to_owned(),
        }
    }

    #[test]
    fn a_pair_nobody_publishes_is_priced_through_the_currency_both_publish_against() {
        // The Paraguayan central bank prices dollars in guaranies, the Russian
        // one dollars in roubles. Neither prices guaranies in roubles.
        let known = [rate("USD", "PYG", 24, "5900", "bcp"), rate("USD", "RUB", 25, "85", "cbr")];
        let cross = best_rate(&known, "PYG", "RUB").expect("a cross rate");
        // 1 PYG = 1/5900 USD = 85/5900 RUB.
        assert_eq!(cross.rate.round_dp(12), Decimal::from_str("0.014406779661").expect("a decimal"));
        // As old as its older leg, and saying where it came from.
        assert_eq!(cross.on_date, NaiveDate::from_ymd_opt(2026, 9, 24).expect("a date"));
        assert_eq!(cross.source, "bcp+cbr via USD");
    }

    #[test]
    fn a_stated_rate_beats_a_derived_one_of_the_same_day_and_loses_to_a_fresher_one() {
        let known = [
            rate("PYG", "RUB", 20, "0.0140", "manual"),
            rate("USD", "PYG", 24, "5900", "bcp"),
            rate("USD", "RUB", 24, "85", "cbr"),
        ];
        // The cross rate is four days fresher than the one a person typed.
        assert!(best_rate(&known, "PYG", "RUB").expect("a rate").source.contains("via USD"));

        let known = [
            rate("PYG", "RUB", 24, "0.0140", "manual"),
            rate("USD", "PYG", 24, "5900", "bcp"),
            rate("USD", "RUB", 24, "85", "cbr"),
        ];
        assert_eq!(best_rate(&known, "PYG", "RUB").expect("a rate").source, "manual");
    }

    #[test]
    fn a_rate_recorded_the_other_way_round_answers_inverted() {
        let known = [rate("USD", "PYG", 24, "5000", "bcp")];
        let inverted = best_rate(&known, "PYG", "USD").expect("an inverted rate");
        assert_eq!(inverted.rate, Decimal::from_str("0.0002").expect("a decimal"));
        assert_eq!(inverted.base_currency, "PYG");
    }

    #[test]
    fn nothing_known_is_no_answer_rather_than_a_guess() {
        let known = [rate("USD", "PYG", 24, "5900", "bcp")];
        assert!(best_rate(&known, "EUR", "RUB").is_none());
    }
}
