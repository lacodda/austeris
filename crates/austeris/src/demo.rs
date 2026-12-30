//! The `demo` subcommand: a fictional household, so an installation is not
//! empty on the day it is first opened.
//!
//! Everything here is made up - the people, the accounts, the amounts and the
//! prices - which is the point: screenshots for the documentation, and a stand
//! somebody can look at, without a real number anywhere near either.
//!
//! It writes through each service's own repository, one schema at a time, so
//! the demo obeys the same rules a person typing would: the ledger refuses an
//! entry that does not balance whether a person or this file posted it. This is
//! the composition root, the one place allowed to hold every service's pool.
//!
//! Seeding is idempotent. Accounts and categories are found by name before
//! they are created, entries carry an idempotency key made from their day, and
//! prices are upserted - so running it again fills in the days since the last
//! run and duplicates nothing, and a run that died halfway is finished by the
//! next one.

use std::fmt::Write as _;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use austeris_common::{Actor, Config, db};
use austeris_dashboard::repository::{self as dashboard, PaydayPlan};
use austeris_imports::{book::Said, model::Origin, receive, repository as imports};
use austeris_ledger::exchange::{self, Money};
use austeris_ledger::model::{AccountKind, CounterpartyKind, EntryStatus, Flow, Purpose};
use austeris_ledger::repository::{self as ledger, CounterpartyChoice, EntryChanges, EntryFilter, NewEntry, NewLine, NewPlace, Reconciling, Side};
use austeris_market::model::Kind;
use austeris_market::repository as market;
use austeris_portfolio::model::{TradeBody, TradeKind};
use austeris_portfolio::services::Local;
use austeris_portfolio::trade;
use chrono::{Datelike, Days, NaiveDate, NaiveTime, Timelike, Utc};
use rust_decimal::Decimal;
use sqlx::PgPool;
use uuid::Uuid;

use crate::service::Service;

/// The address the demo household signs in with.
pub const EMAIL: &str = "demo@austeris.local";

/// Its password. Printed, documented, and meant to be: nothing behind it is
/// real, and the demo refuses to share an installation with anything that is.
pub const PASSWORD: &str = "austeris-demo";

/// How far back the books go.
const DAYS: u64 = 120;

/// Where each entry and price says it came from.
const SOURCE: &str = "demo";

/// How many days a card payment stays held before the bank posts it.
const HELD_DAYS: u64 = 2;

/// Who the books say wrote what the demo seeds: the demo, under its own name,
/// as every entry it posts says on itself.
fn demo() -> Actor {
    Actor::module(Some(SOURCE))
}

/// Whether `AUSTERIS_DEMO` asks `serve` to seed before it starts.
#[must_use]
pub fn requested() -> bool {
    std::env::var("AUSTERIS_DEMO").is_ok_and(|value| value == "true")
}

/// The pools the demo writes to, one per schema it touches.
pub struct Books {
    /// People and sessions.
    pub identity: PgPool,
    /// Accounts, categories and entries.
    pub ledger: PgPool,
    /// Instruments and prices.
    pub market: PgPool,
    /// What the first screen keeps of its own: visits, a payday, its bills.
    pub dashboard: PgPool,
    /// Receipts - when the installation runs the imports.
    pub imports: Option<PgPool>,
    /// Trades and snapshots - when the installation runs the portfolio.
    pub portfolio: Option<PgPool>,
}

/// What a seeding run did.
#[derive(Debug)]
pub struct Seeded {
    /// Whether the household was created by this run rather than found.
    pub created: bool,
    /// Entries posted by this run; earlier days are already there.
    pub entries: usize,
    /// Trades recorded by this run.
    pub trades: usize,
}

impl Seeded {
    /// Says what happened and how to sign in, where an operator will see it.
    ///
    /// Printed rather than logged, like the first account's password: this is
    /// something a person reads off a terminal and types.
    pub fn report(&self) {
        println!();
        if self.created {
            println!("  A demo household was created. Everything in it is made up.");
        } else {
            println!(
                "  The demo household is here; {} new entries and {} new trades bring it up to today.",
                self.entries, self.trades
            );
        }
        println!();
        println!("      email:    {EMAIL}");
        println!("      password: {PASSWORD}");
        println!();
    }
}

/// Runs the subcommand: brings every schema up and seeds it.
///
/// # Errors
///
/// Returns an error when the database cannot be reached, when a real person
/// already has an account here, or when a write fails.
pub async fn run() -> Result<()> {
    let config = Config::from_env()?;
    let open = |service: Service| {
        let config = config.clone();
        async move {
            let (Some(schema), Some(migrator)) = (service.schema(), service.migrator()) else {
                bail!("{service} owns no schema");
            };
            let pool = db::connect(&config, schema).await?;
            austeris_common::migrate::run(&pool, migrator)
                .await
                .with_context(|| format!("migrating the {schema} schema"))?;
            Ok(pool)
        }
    };

    let module = |service: Service| {
        let open = &open;
        async move {
            if service.is_switched_off() {
                return Ok::<_, anyhow::Error>(None);
            }
            open(service).await.map(Some)
        }
    };

    let books = Books {
        identity: open(Service::Identity).await?,
        ledger: open(Service::Ledger).await?,
        market: open(Service::Market).await?,
        dashboard: open(Service::Dashboard).await?,
        imports: module(Service::Imports).await?,
        portfolio: module(Service::Portfolio).await?,
    };
    seed(&books).await?.report();
    Ok(())
}

/// Fills the installation with the demo household, or tops it up to today.
///
/// # Errors
///
/// Returns an error when anyone but the demo household can sign in here - the
/// demo writes shared prices a real installation relies on, so it never shares
/// one - or when a write fails.
pub async fn seed(books: &Books) -> Result<Seeded> {
    let people = austeris_identity::routes::people(&books.identity).await?;
    let others: Vec<&String> = people.iter().filter(|email| !email.eq_ignore_ascii_case(EMAIL)).collect();
    if !others.is_empty() {
        bail!(
            "this installation has {} account(s) that are not the demo's; the demo only fills an empty one (start from an empty database to see it)",
            others.len()
        );
    }

    let (owner, created) = match austeris_identity::routes::person(&books.identity, EMAIL).await? {
        Some(id) => (id, false),
        None => (austeris_identity::routes::create_person(&books.identity, EMAIL, PASSWORD).await?, true),
    };

    let today = Utc::now().date_naive();
    let first = today - Days::new(DAYS);

    let household = Household::open(&books.ledger, owner).await?;
    let mut entries = 0;
    for day in first.iter_days().take_while(|day| *day <= today) {
        // What a dollar cost in euros, for the one account kept in dollars -
        // recorded before the day's entries, because the exchange before a trip
        // is measured against it.
        ledger::record_rate(&books.ledger, "USD", "EUR", day, usd_in_eur(day), SOURCE).await?;
        // A dollar stablecoin, the money on the coin exchange: worth a dollar.
        ledger::record_rate(&books.ledger, "USDT", "EUR", day, usd_in_eur(day), SOURCE).await?;
        let mut day_entries = household.day(day, today);
        if let Some(exchange) = household.exchange(&books.ledger, owner, day).await? {
            day_entries.push(exchange);
        }
        for entry in day_entries {
            if ledger::post_entry(&books.ledger, owner, &demo(), &entry).await?.created {
                entries += 1;
            }
        }
    }
    post_what_the_bank_has_taken(&books.ledger, owner, today).await?;
    buttons(&books.ledger, owner, &household.shops).await?;
    memory(&books.ledger, owner, household.shops.grocer, today).await?;

    prices(&books.market, first, today).await?;
    let trades = match &books.portfolio {
        Some(pool) => portfolio(&books.ledger, &books.market, pool, owner, first, today).await?,
        None => 0,
    };

    // The rest of the screens: what waits to be sorted, what the bank said,
    // what is left until payday, and receipts read in. After the trades,
    // whose money a reconciled balance has in it.
    household.drafts(&books.ledger, owner, today).await?;
    household.reconciled(&books.ledger, owner, today).await?;
    until_payday(&books.dashboard, owner, today).await?;
    if let Some(pool) = &books.imports {
        household.receipts(&books.ledger, pool, owner, today).await?;
    }
    Ok(Seeded { created, entries, trades })
}

/// What the household expects on the first of the month.
const SALARY: i64 = 4_000;

/// When the household is next paid and what it has to pay before then, and
/// that it last looked a week ago - so the first screen says what is free to
/// spend a day and what changed since.
///
/// Said when nothing is, and again when the payday it said has passed; one a
/// person said while trying the demo is theirs.
async fn until_payday(pool: &PgPool, owner: Uuid, today: NaiveDate) -> Result<()> {
    dashboard::welcome(pool, owner, "EUR").await?;
    if dashboard::previous_visit(pool, owner, today).await?.is_none() {
        dashboard::visit(pool, owner, today - Days::new(7)).await?;
    }

    let ours = |plan: &PaydayPlan| plan.amount == Some(Decimal::from(SALARY)) && plan.currency.as_deref() == Some("EUR");
    match dashboard::payday(pool, owner).await? {
        Some(plan) if plan.on_date >= today || !ours(&plan) => return Ok(()),
        Some(_) => {
            dashboard::forget_payday(pool, owner).await?;
        }
        None => {}
    }
    let next = today
        .with_day(1)
        .and_then(|first| first.checked_add_months(chrono::Months::new(1)))
        .context("there is no next month")?;
    let plan = PaydayPlan {
        on_date: next,
        amount: Some(Decimal::from(SALARY)),
        currency: Some("EUR".to_owned()),
    };
    dashboard::set_payday(pool, owner, &plan).await?;
    for (name, cents, days_before) in [("Internet", 29_90, 4), ("Phone", 18_00, 2)] {
        let due = (next - Days::new(days_before)).max(today);
        dashboard::add_bill(pool, owner, name, Decimal::new(cents, 2), "EUR", due).await?;
    }
    Ok(())
}

/// An electronic invoice in the shape SIFEN gives one, which is what the
/// imports module reads: made up, like everything here.
struct Invoice {
    on: NaiveDate,
    number: &'static str,
    shop: &'static str,
    city: &'static str,
    /// SIFEN's code for how it was paid: 1 is cash, 4 a debit card.
    paid_by: u8,
    items: &'static [(&'static str, u32)],
}

impl Invoice {
    fn xml(&self) -> String {
        let total: u32 = self.items.iter().map(|(_, amount)| amount).sum();
        let mut items = String::new();
        for (what, amount) in self.items {
            let _ = write!(
                items,
                "<gCamItem><dDesProSer>{what}</dDesProSer><dDesUniMed>UNI</dDesUniMed><dCantProSer>1</dCantProSer>\
                 <gValorItem><dTotBruOpeItem>{amount}</dTotBruOpeItem>\
                 <gValorRestaItem><dTotOpeItem>{amount}</dTotOpeItem></gValorRestaItem></gValorItem></gCamItem>"
            );
        }
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <!-- Made up for austeris's demo: no such shop, no such sale. -->\n\
             <rDE xmlns=\"{namespace}\"><DE>\
             <gTimb><iTiDE>1</iTiDE><dEst>001</dEst><dPunExp>001</dPunExp><dNumDoc>{number}</dNumDoc></gTimb>\
             <gDatGralOpe><dFeEmiDE>{on}T18:20:00</dFeEmiDE><gOpeCom><cMoneOpe>PYG</cMoneOpe></gOpeCom>\
             <gEmis><dNomEmi>{shop}</dNomEmi><dDesCiuEmi>{city}</dDesCiuEmi></gEmis></gDatGralOpe>\
             <gDtipDE><gCamCond><iCondOpe>1</iCondOpe><gPaConEIni><iTiPago>{paid_by}</iTiPago>\
             <dMonTiPag>{total}</dMonTiPag><cMoneTiPag>PYG</cMoneTiPag></gPaConEIni></gCamCond>{items}</gDtipDE>\
             <gTotSub><dTotOpe>{total}</dTotOpe><dTotGralOpe>{total}</dTotGralOpe></gTotSub>\
             </DE></rDE>\n",
            namespace = austeris_imports::sifen::NAMESPACE,
            number = self.number,
            on = self.on,
            shop = self.shop,
            city = self.city,
            paid_by = self.paid_by,
        )
    }
}

/// Posts the card payments held for longer than a bank takes, as of today.
///
/// A payment is seeded held when it is recent; a run days later finds it
/// still held - its key says it is already there - and posts it on the day the
/// bank would have. Only the demo's own: a hold someone recorded while looking
/// around, or a receipt read in from another currency, waits for whoever made
/// it to say what the bank took - a restart is not a bank.
async fn post_what_the_bank_has_taken(pool: &PgPool, owner: Uuid, today: NaiveDate) -> Result<()> {
    let held = ledger::entries(
        pool,
        owner,
        &EntryFilter {
            status: Some(EntryStatus::Pending),
            limit: 200,
            ..EntryFilter::default()
        },
    )
    .await?;
    for entry in held.into_iter().filter(|entry| entry.source.as_deref() == Some(SOURCE)) {
        let posted_on = entry.occurred_on + Days::new(HELD_DAYS);
        if posted_on <= today {
            ledger::clear_entry(pool, owner, &demo(), entry.id, posted_on, None).await?;
        }
    }
    Ok(())
}

/// What the household's books remember beyond their entries: the receipt of
/// the latest groceries kept with them, that entry's description put right,
/// and a payment typed twice whose second copy was deleted - so the history,
/// the files and the trash are not empty on a fresh stand.
///
/// Made when nothing of the kind is there yet, and only then, like the
/// buttons: a person trying the demo who erases the trash is not overruled by
/// the next run.
async fn memory(pool: &PgPool, owner: Uuid, grocer: Uuid, today: NaiveDate) -> Result<()> {
    if ledger::anything_remembered(pool, owner).await? {
        return Ok(());
    }
    let latest = ledger::entries(
        pool,
        owner,
        &EntryFilter {
            counterparty_id: Some(grocer),
            status: Some(EntryStatus::Cleared),
            limit: 1,
            ..EntryFilter::default()
        },
    )
    .await?;
    let Some(groceries) = latest.into_iter().next() else {
        return Ok(());
    };

    let paid = groceries.lines.iter().find(|line| line.side == austeris_ledger::model::LineSide::Account);
    if let Some(paid) = paid {
        let pdf = receipt("Corner Grocer", groceries.occurred_on, -paid.amount, &paid.currency);
        ledger::attach(pool, owner, &demo(), groceries.id, "receipt.pdf", "application/pdf", &pdf).await?;
    }
    let changes = EntryChanges {
        description: Some("groceries for the week".to_owned()),
        ..EntryChanges::default()
    };
    ledger::change_entry(pool, owner, &demo(), groceries.id, &changes).await?;

    // The same payment typed a second time, and the second one deleted.
    let twice = NewEntry {
        occurred_on: groceries.occurred_on,
        description: groceries.description.clone(),
        idempotency_key: Some(format!("{SOURCE}:{today}:typed-twice")),
        source: Some(SOURCE.to_owned()),
        counterparty: Some(CounterpartyChoice::Existing(grocer)),
        lines: groceries
            .lines
            .iter()
            .filter_map(|line| {
                let side = match (line.side, line.account_id, line.category_id) {
                    (austeris_ledger::model::LineSide::Account, Some(account), _) => Side::Account(account),
                    (austeris_ledger::model::LineSide::Category, _, Some(category)) => Side::Category(category),
                    _ => return None,
                };
                Some(NewLine {
                    side,
                    amount: line.amount,
                    currency: line.currency.clone(),
                    note: line.note.clone(),
                })
            })
            .collect(),
        ..NewEntry::default()
    };
    let posted = ledger::post_entry(pool, owner, &demo(), &twice).await?;
    ledger::delete_entry(pool, owner, &demo(), posted.entry.id).await?;
    Ok(())
}

/// A shop's receipt as a one-page PDF: made up, like everything here.
///
/// Written by hand rather than with a library: a page of monospaced text is a
/// few objects and a table of where each starts, and the table is the only
/// part that has to be counted.
fn receipt(shop: &str, day: NaiveDate, total: Decimal, currency: &str) -> Vec<u8> {
    // A string, so the columns below pad it: a decimal's own formatting does
    // not take a width.
    let amount = total.round_dp(2).to_string();
    let lines = [
        shop.to_owned(),
        day.format("%Y-%m-%d").to_string(),
        String::new(),
        format!("{:<16}{:>10}", "Groceries", amount),
        format!("{:<16}{:>10}", format!("TOTAL {currency}"), amount),
        String::new(),
        "Thank you - this receipt is made up.".to_owned(),
    ];
    // Writing into a String cannot fail; the results say nothing.
    let mut text = String::from("BT /F1 9 Tf 12 280 Td 12 TL\n");
    for line in &lines {
        let escaped = line.replace('\\', "\\\\").replace('(', "\\(").replace(')', "\\)");
        let _ = writeln!(text, "({escaped}) Tj T*");
    }
    text.push_str("ET\n");

    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 240 300] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>".to_owned(),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Courier >>".to_owned(),
        format!("<< /Length {} >>\nstream\n{text}endstream", text.len()),
    ];
    let mut pdf = String::from("%PDF-1.4\n");
    let mut offsets = Vec::with_capacity(objects.len());
    for (number, object) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        let _ = write!(pdf, "{} 0 obj\n{object}\nendobj\n", number + 1);
    }
    let xref = pdf.len();
    let _ = write!(pdf, "xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
    for offset in offsets {
        // Twenty bytes to an entry, the trailing space included.
        let _ = writeln!(pdf, "{offset:010} 00000 n ");
    }
    let _ = write!(pdf, "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objects.len() + 1);
    pdf.into_bytes()
}

/// The household's buttons: what it pays most often, each made from its
/// latest payment - one posted the day it was made, when there is one.
///
/// Made when it has none, so the screen they sit on is not empty on a fresh
/// stand - and only then: a person trying the demo who deletes or reorders
/// them is not overruled by the next run.
async fn buttons(pool: &PgPool, owner: Uuid, shops: &Shops) -> Result<()> {
    if !ledger::templates(pool, owner).await?.is_empty() {
        return Ok(());
    }
    // The amount is kept where the price is the price, and asked for where
    // every receipt is another.
    let wanted = [
        (shops.grocer, "Groceries", true),
        (shops.bistro, "Dinner out", true),
        (shops.transit, "Metro", false),
        (shops.landlord, "Rent", false),
    ];
    for (shop, name, ask_amount) in wanted {
        let recent = ledger::entries(
            pool,
            owner,
            &EntryFilter {
                counterparty_id: Some(shop),
                status: Some(EntryStatus::Cleared),
                limit: 30,
                ..EntryFilter::default()
            },
        )
        .await?;
        // One posted the day it was made, so the button records a posted
        // payment; on a stand seeded a day at a time every card payment went
        // through a hold, and then the latest is the one the button copies.
        let chosen = recent
            .iter()
            .find(|entry| entry.cleared_on == Some(entry.occurred_on))
            .or_else(|| recent.first());
        if let Some(entry) = chosen {
            ledger::template_from_entry(pool, owner, entry.id, name, ask_amount)
                .await
                .with_context(|| format!("making the demo's `{name}` button"))?;
        }
    }
    Ok(())
}

/// The household's accounts, categories and the people and shops it deals
/// with, found or created.
struct Household {
    shops: Shops,
    everyday: Uuid,
    cash: Uuid,
    savings: Uuid,
    travel: Uuid,
    salary: Uuid,
    side_work: Uuid,
    rent: Uuid,
    utilities: Uuid,
    groceries: Uuid,
    eating_out: Uuid,
    transport: Uuid,
    health: Uuid,
    fun: Uuid,
    trips: Uuid,
}

impl Household {
    async fn open(pool: &PgPool, owner: Uuid) -> Result<Self> {
        let account = |kind, name: &'static str, currency: &'static str, opening: i64| async move {
            match ledger::account_by_name(pool, owner, name).await? {
                Some(found) => Ok::<_, anyhow::Error>(found.id),
                None => Ok(ledger::create_account(pool, owner, kind, name, currency, Decimal::from(opening)).await?.id),
            }
        };

        let everyday = account(AccountKind::Bank, "Everyday", "EUR", 2_400).await?;
        let cash = account(AccountKind::Cash, "Cash", "EUR", 180).await?;
        let savings = account(AccountKind::Deposit, "Savings", "EUR", 8_000).await?;
        let travel = account(AccountKind::Card, "Travel card", "USD", 1_500).await?;

        let home = category(pool, owner, None, Flow::Expense, "Home").await?;
        let food = category(pool, owner, None, Flow::Expense, "Food").await?;
        let salary = category(pool, owner, None, Flow::Income, "Salary").await?;
        let rent = category(pool, owner, Some(home), Flow::Expense, "Rent").await?;
        let utilities = category(pool, owner, Some(home), Flow::Expense, "Utilities").await?;
        let groceries = category(pool, owner, Some(food), Flow::Expense, "Groceries").await?;
        let eating_out = category(pool, owner, Some(food), Flow::Expense, "Eating out").await?;
        let transport = category(pool, owner, None, Flow::Expense, "Transport").await?;
        let health = category(pool, owner, None, Flow::Expense, "Health").await?;
        let fun = category(pool, owner, None, Flow::Expense, "Fun").await?;
        let shops = Shops {
            employer: counterparty(pool, owner, "Northwind Works", CounterpartyKind::Organisation, salary).await?,
            landlord: counterparty(pool, owner, "Mrs Alder", CounterpartyKind::Person, rent).await?,
            power: counterparty(pool, owner, "Brightline Energy", CounterpartyKind::Service, utilities).await?,
            grocer: counterparty(pool, owner, "Corner Grocer", CounterpartyKind::Shop, groceries).await?,
            bistro: counterparty(pool, owner, "Bistro Nine", CounterpartyKind::Shop, eating_out).await?,
            transit: counterparty(pool, owner, "Metro Line", CounterpartyKind::Service, transport).await?,
            pharmacy: counterparty(pool, owner, "Greenleaf Pharmacy", CounterpartyKind::Shop, health).await?,
            cinema: counterparty(pool, owner, "Lumen Cinema", CounterpartyKind::Shop, fun).await?,
        };
        Ok(Self {
            shops,
            everyday,
            cash,
            savings,
            travel,
            salary,
            side_work: category(pool, owner, None, Flow::Income, "Side work").await?,
            rent,
            utilities,
            groceries,
            eating_out,
            transport,
            health,
            fun,
            trips: category(pool, owner, None, Flow::Expense, "Trips").await?,
        })
    }

    /// What happened on one day.
    ///
    /// Decided by the day alone: the same day always yields the same entries,
    /// which is what lets a second run recognise the first one's by key. A
    /// card payment made in the last days before `today` is held, the way the
    /// bank has it.
    fn day(&self, day: NaiveDate, today: NaiveDate) -> Vec<NewEntry> {
        let mut dice = Dice::for_day(day);
        let mut out = Vec::new();
        let held = day + Days::new(HELD_DAYS) > today;
        let shops = &self.shops;
        let mut spend = |key: &str, (account, currency): (Uuid, &str), (category, shop): (Uuid, Option<Uuid>), amount: Decimal, what: &str| {
            let mut entry = movement(day, key, (account, currency), Side::Category(category), -amount, what);
            entry.counterparty = shop.map(CounterpartyChoice::Existing);
            entry.pending = held && account != self.cash;
            out.push(entry);
        };
        let eur = |account| (account, "EUR");

        match day.day() {
            3 => spend("rent", eur(self.everyday), (self.rent, Some(shops.landlord)), Decimal::from(1_150), "Rent"),
            11 => spend(
                "power",
                eur(self.everyday),
                (self.utilities, Some(shops.power)),
                dice.cents(70, 140),
                "Power and water",
            ),
            _ => {}
        }
        if dice.chance(38) {
            let account = if dice.chance(25) { self.cash } else { self.everyday };
            spend(
                "groceries",
                eur(account),
                (self.groceries, Some(shops.grocer)),
                dice.cents(18, 115),
                "Groceries",
            );
        }
        if day.weekday().number_from_monday() >= 5 && dice.chance(55) {
            spend("out", eur(self.cash), (self.eating_out, Some(shops.bistro)), dice.cents(14, 68), "Dinner out");
        }
        if dice.chance(20) {
            spend(
                "transport",
                eur(self.everyday),
                (self.transport, Some(shops.transit)),
                dice.cents(9, 48),
                "Fuel and tickets",
            );
        }
        if dice.chance(5) {
            spend(
                "health",
                eur(self.everyday),
                (self.health, Some(shops.pharmacy)),
                dice.cents(12, 90),
                "Pharmacy",
            );
        }
        if dice.chance(9) {
            spend(
                "fun",
                eur(self.everyday),
                (self.fun, Some(shops.cinema)),
                dice.cents(10, 75),
                "Cinema and books",
            );
        }
        // A trip abroad every other month, paid in dollars from the card kept
        // in dollars - so the balances page has a second currency to convert,
        // and a tag and a place to gather the trip by.
        if day.month().is_multiple_of(2) && (12..=16).contains(&day.day()) {
            spend("trip", (self.travel, "USD"), (self.trips, None), dice.cents(40, 160), "Travelling");
            if let Some(entry) = out.last_mut() {
                entry.tags = vec![trip_tag(day)];
                entry.place = Some(NewPlace {
                    country: "US".to_owned(),
                    city: Some("Boston".to_owned()),
                });
            }
        }

        let mut earn = |key: &str, category: Uuid, from: Option<Uuid>, amount: Decimal, what: &str| {
            let mut entry = movement(day, key, (self.everyday, "EUR"), Side::Category(category), amount, what);
            entry.counterparty = from.map(CounterpartyChoice::Existing);
            out.push(entry);
        };
        // Enough to pay for a month with some left: the month's spending from
        // the everyday account comes to about 3 750, and a salary short of
        // that left the account below nothing by the last day of a month.
        if day.day() == 1 {
            earn("salary", self.salary, Some(shops.employer), Decimal::from(SALARY), "Salary");
        }
        if day.day() == 18 && !day.month().is_multiple_of(3) {
            earn("side", self.side_work, None, dice.cents(250, 620), "Invoice paid");
        }

        out.extend(self.transfers(day));
        out
    }

    /// Two payments nobody has said the purpose of: money out of the wallet,
    /// and a card payment to a shop whose name says nothing - so there is
    /// something to sort. By a key without a day, so one that a person sorted
    /// is not made a second time.
    async fn drafts(&self, pool: &PgPool, owner: Uuid, today: NaiveDate) -> Result<()> {
        for (key, account, cents, days_ago, what) in [
            ("wallet", self.cash, 12_50, 1, "Cash - what for?"),
            ("card", self.everyday, 38_90, 3, "MRK*4471 ONLINE"),
        ] {
            let day = today - Days::new(days_ago);
            let mut entry = movement(day, key, (account, "EUR"), Side::Unsorted, Decimal::new(-cents, 2), what);
            entry.idempotency_key = Some(format!("{SOURCE}:draft:{key}"));
            ledger::post_entry(pool, owner, &demo(), &entry).await?;
        }
        Ok(())
    }

    /// Last week's look at the bank and into the wallet: the bank agreed, and
    /// the wallet was a coffee short. Once for each account; a person's own
    /// reconciliation is not followed by one of the demo's.
    async fn reconciled(&self, pool: &PgPool, owner: Uuid, today: NaiveDate) -> Result<()> {
        let on = today - Days::new(6);
        for (account, short) in [(self.everyday, Decimal::ZERO), (self.cash, Decimal::new(3_40, 2))] {
            if ledger::reconciliations(pool, owner, account).await?.is_none_or(|known| !known.is_empty()) {
                continue;
            }
            let balances = ledger::balances(pool, owner, on).await?;
            let Some(books) = balances.iter().find(|balance| balance.account_id == account) else {
                continue;
            };
            if let Reconciling::NoCategory(error) = ledger::reconcile(pool, owner, &demo(), account, on, books.amount - short).await? {
                return Err(error);
            }
        }
        Ok(())
    }

    /// Two receipts from a week in Asuncion, in guaranies: the one paid by the
    /// travel card is in the books, held until the bank says what it took in
    /// dollars; the one paid in cash waits to be told from what.
    async fn receipts(&self, ledger_pool: &PgPool, pool: &PgPool, owner: Uuid, today: NaiveDate) -> Result<()> {
        let any = imports::Filter {
            limit: 1,
            ..imports::Filter::default()
        };
        if !imports::documents(pool, owner, any).await?.is_empty() {
            return Ok(());
        }
        let on = today - Days::new(1);
        // What a guarani was worth in dollars, near enough: the receipt paid
        // from an account in dollars is valued at it.
        ledger::record_rate(ledger_pool, "PYG", "USD", on, Decimal::new(136, 6), SOURCE).await?;

        let books = austeris_imports::ledger::Local(Arc::new(austeris_ledger::grpc::Service::in_process(ledger_pool.clone())));
        let pharmacy = Invoice {
            on,
            number: "0000456",
            shop: "FARMACIA DEL PUERTO",
            city: "ASUNCION (DISTRITO)",
            paid_by: 4,
            items: &[("PROTECTOR SOLAR FPS 50", 89_000), ("AGUA MINERAL 2L", 9_000)],
        };
        let market = Invoice {
            on,
            number: "0001812",
            shop: "MERCADO LA LOMA",
            city: "ASUNCION (DISTRITO)",
            paid_by: 1,
            items: &[("CHIPA X 6", 18_000), ("YERBA MATE 500G", 21_500), ("NARANJA X KG", 7_400)],
        };
        let by_card = Said {
            account: Some(self.travel),
            category: Some(self.trips),
            ..Said::default()
        };
        for (name, invoice, said) in [("farmacia.xml", pharmacy, by_card), ("mercado.xml", market, Said::default())] {
            receive::receive(pool, &books, owner, name, invoice.xml().as_bytes(), Origin::Upload, said).await?;
        }
        Ok(())
    }

    /// Money moved between the household's own accounts on a day: the case
    /// double entry makes the same as any other movement.
    fn transfers(&self, day: NaiveDate) -> Vec<NewEntry> {
        let mut out = Vec::new();
        if day.weekday().number_from_monday() == 1 {
            out.push(movement(
                day,
                "atm",
                (self.everyday, "EUR"),
                Side::Account(self.cash),
                Decimal::from(-200),
                "Cash machine",
            ));
        }
        if day.day() == 5 {
            out.push(movement(
                day,
                "save",
                (self.everyday, "EUR"),
                Side::Account(self.savings),
                Decimal::from(-500),
                "Into savings",
            ));
        }
        out
    }
}

impl Household {
    /// Euros changed into dollars two days before each trip, at an exchange
    /// office that keeps a percent and a half - so the fee category has
    /// something in it, and the balances page a conversion to show.
    async fn exchange(&self, pool: &PgPool, owner: Uuid, day: NaiveDate) -> Result<Option<NewEntry>> {
        if !(day.month().is_multiple_of(2) && day.day() == 10) {
            return Ok(None);
        }

        let given = Decimal::from(400);
        let rate = usd_in_eur(day) * Decimal::new(1015, 3);
        let got = (given / rate).round_dp(2);
        let reference = ledger::rate_in_force(pool, "USD", "EUR", day).await?;
        let plan = exchange::plan(
            Money {
                amount: given,
                currency: "EUR".to_owned(),
            },
            Money {
                amount: got,
                currency: "USD".to_owned(),
            },
            reference,
        )?;
        let fees = if plan.has_fee() {
            Some(ledger::purpose_category(pool, owner, Purpose::ExchangeFees).await?.id)
        } else {
            None
        };

        Ok(Some(NewEntry {
            occurred_on: day,
            description: "Dollars for the trip".to_owned(),
            idempotency_key: Some(format!("{SOURCE}:{day}:exchange")),
            source: Some(SOURCE.to_owned()),
            tags: vec![trip_tag(day)],
            lines: plan.lines(Side::Account(self.everyday), Side::Account(self.travel), fees)?,
            ..NewEntry::default()
        }))
    }
}

/// The people and shops the household pays and is paid by.
struct Shops {
    employer: Uuid,
    landlord: Uuid,
    power: Uuid,
    grocer: Uuid,
    bistro: Uuid,
    transit: Uuid,
    pharmacy: Uuid,
    cinema: Uuid,
}

/// The tag a trip's money is gathered by: one per trip, named for its month.
fn trip_tag(day: NaiveDate) -> String {
    format!("trip-{}", day.format("%Y-%m"))
}

/// A counterparty, found by name or created with what it is and what money
/// spent there is usually for.
async fn counterparty(pool: &PgPool, owner: Uuid, name: &str, kind: CounterpartyKind, usual: Uuid) -> Result<Uuid> {
    match ledger::counterparty_by_name(pool, owner, name).await? {
        Some(found) => Ok(found.id),
        None => Ok(ledger::create_counterparty(pool, owner, name, Some(kind), Some(usual), None).await?.id),
    }
}

/// What a dollar cost in euros on a day, in the demo's invented market.
fn usd_in_eur(day: NaiveDate) -> Decimal {
    wave(day, 0.92, 0.03, 45.0)
}

/// A category under `parent`, found by name or created.
async fn category(pool: &PgPool, owner: Uuid, parent: Option<Uuid>, flow: Flow, name: &str) -> Result<Uuid> {
    let existing = ledger::categories(pool, owner)
        .await?
        .into_iter()
        .find(|c| c.parent_id == parent && c.name == name);
    match existing {
        Some(found) => Ok(found.id),
        None => Ok(ledger::create_category(pool, owner, parent, flow, name).await?.id),
    }
}

/// A two-line entry: `amount` on the account, its opposite on the other side.
fn movement(day: NaiveDate, key: &str, (account, currency): (Uuid, &str), other: Side, amount: Decimal, what: &str) -> NewEntry {
    NewEntry {
        occurred_on: day,
        description: what.to_owned(),
        idempotency_key: Some(format!("{SOURCE}:{day}:{key}")),
        source: Some(SOURCE.to_owned()),
        lines: vec![
            NewLine {
                side: Side::Account(account),
                amount,
                currency: currency.to_owned(),
                note: String::new(),
            },
            NewLine {
                side: other,
                amount: -amount,
                currency: currency.to_owned(),
                note: String::new(),
            },
        ],
        ..NewEntry::default()
    }
}

/// The demo's invented instruments: ticker, kind, name, and the level, swing
/// and period of the wave their price follows.
const INSTRUMENTS: [(&str, Kind, &str, f64, f64, f64); 2] = [
    ("DMC", Kind::Crypto, "Demo Coin", 54_000.0, 0.12, 30.0),
    ("DWLD", Kind::Fund, "Demo World Index", 112.0, 0.05, 60.0),
];

/// What one of the demo's instruments cost in euros on a day.
fn price_in_eur(symbol: &str, day: NaiveDate) -> Decimal {
    INSTRUMENTS
        .iter()
        .find(|instrument| instrument.0 == symbol)
        .map_or(Decimal::ONE, |&(_, _, _, level, swing, period)| wave(day, level, swing, period))
}

/// Invented instruments, with a price a day that looks like a market.
async fn prices(pool: &PgPool, first: NaiveDate, last: NaiveDate) -> Result<()> {
    // Names nobody trades, so a demo price can never be taken for a real one.
    for (symbol, kind, name, level, swing, period) in INSTRUMENTS {
        let instrument = market::upsert_instrument(pool, kind, symbol, name, None).await?;
        market::bind_source(pool, instrument.id, SOURCE, symbol, 100).await?;
        for day in first.iter_days().take_while(|day| *day <= last) {
            let at = day.and_time(NaiveTime::from_hms_opt(12, 0, 0).unwrap_or_default()).and_utc();
            market::record_price(pool, instrument.id, "EUR", at, wave(day, level, swing, period), SOURCE).await?;
        }
        // A coin trades all day: this hour's price, so the coin is current
        // when the demo has just started rather than stale since noon.
        if kind == Kind::Crypto {
            let now = Utc::now();
            let hour = now.date_naive().and_hms_opt(now.hour(), 0, 0).unwrap_or_default().and_utc();
            market::record_price(pool, instrument.id, "EUR", hour, wave(last, level, swing, period), SOURCE).await?;
        }
    }
    Ok(())
}

/// A trade the demo makes on a day: how many days in, of what, where, how
/// many, and what kind.
struct Planned {
    after_days: u64,
    symbol: &'static str,
    account: &'static str,
    kind: TradeKind,
    quantity: &'static str,
}

/// The demo's trades: an index fund bought a little every fortnight on the
/// broker; a coin bought monthly on an exchange paid in a stablecoin, a
/// little more of it received as a reward for staking, some sold, and some
/// sent on to a wallet of its own.
fn planned() -> Vec<Planned> {
    let mut out: Vec<Planned> = (0..9)
        .map(|n| Planned {
            after_days: 3 + 14 * n,
            symbol: "DWLD",
            account: BROKER,
            kind: TradeKind::Buy,
            quantity: "5",
        })
        .collect();
    out.extend((0..4).map(|n| Planned {
        after_days: 7 + 30 * n,
        symbol: "DMC",
        account: EXCHANGE,
        kind: TradeKind::Buy,
        quantity: "0.02",
    }));
    out.push(Planned {
        after_days: 60,
        symbol: "DMC",
        account: EXCHANGE,
        kind: TradeKind::Receive,
        quantity: "0.001",
    });
    out.push(Planned {
        after_days: 75,
        symbol: "DMC",
        account: EXCHANGE,
        kind: TradeKind::Sell,
        quantity: "0.015",
    });
    out.push(Planned {
        after_days: 90,
        symbol: "DMC",
        account: EXCHANGE,
        kind: TradeKind::Transfer,
        quantity: "0.02",
    });
    out
}

/// The broker the index fund is bought on.
const BROKER: &str = "Broker";
/// The exchange the coin is bought on, whose money is a dollar stablecoin.
const EXCHANGE: &str = "Coin exchange";
/// Where coins are sent to be kept.
const WALLET: &str = "Cold wallet";

/// The household's investments: accounts at a broker and an exchange, the
/// trades on them - recorded through the portfolio module itself, so their
/// money is booked as any trade's is - and one snapshot to compare with.
///
/// Idempotent like the rest: each planned trade is recorded under a key of its
/// own, so a run on a later day - whose four months start a day later, and
/// would put every trade a day later - finds it already there; and a snapshot
/// is taken only when there is none.
async fn portfolio(ledger_pool: &PgPool, market_pool: &PgPool, pool: &PgPool, owner: Uuid, first: NaiveDate, today: NaiveDate) -> Result<usize> {
    let books = Local(Arc::new(austeris_ledger::grpc::Service::in_process(ledger_pool.clone())));
    let prices = Local(Arc::new(austeris_market::grpc::Service::in_process(market_pool.clone())));
    let broker = account(ledger_pool, owner, AccountKind::Brokerage, BROKER, "EUR", 6_000).await?;
    let exchange = account(ledger_pool, owner, AccountKind::CryptoWallet, EXCHANGE, "USDT", 6_000).await?;
    let wallet = account(ledger_pool, owner, AccountKind::CryptoWallet, WALLET, "EUR", 0).await?;
    let instruments = market::instruments(market_pool).await?;
    let instrument = |symbol: &str| {
        instruments
            .iter()
            .find(|instrument| instrument.symbol == symbol)
            .map(|instrument| instrument.id)
    };

    let mut recorded = 0;
    for plan in planned() {
        let day = first + Days::new(plan.after_days);
        let at = day.and_time(NaiveTime::from_hms_opt(14, 0, 0).unwrap_or_default()).and_utc();
        let Some(instrument_id) = instrument(plan.symbol) else {
            bail!("the demo's {} is not in the market", plan.symbol);
        };
        let account_id = if plan.account == BROKER { broker } else { exchange };
        if at > Utc::now() {
            continue;
        }
        // The broker is in euros, the market's own; the exchange's money is
        // worth a dollar.
        let in_eur = price_in_eur(plan.symbol, day);
        let price = if plan.account == BROKER {
            in_eur
        } else {
            (in_eur / usd_in_eur(day)).round_dp(2)
        };
        let quantity: Decimal = plan.quantity.parse()?;
        let body = TradeBody {
            kind: plan.kind,
            account_id,
            to_account_id: (plan.kind == TradeKind::Transfer).then_some(wallet),
            instrument_id,
            quantity,
            price: (plan.kind != TradeKind::Transfer).then_some(price),
            // A euro and a half a fund order; a tenth of a percent on the
            // exchange; what the network takes, in coins, to send them; and
            // nothing to receive a reward, which is worth the day's price.
            fee: Some(match (plan.kind, plan.account) {
                (TradeKind::Receive, _) => Decimal::ZERO,
                (TradeKind::Transfer, _) => Decimal::new(2, 4),
                (_, BROKER) => Decimal::new(15, 1),
                _ => (quantity * price / Decimal::from(1000)).round_dp(2),
            }),
            occurred_at: at.fixed_offset(),
            note: String::new(),
        };
        // Named by what it is in the plan, never by its day: the day moves.
        let kind = match plan.kind {
            TradeKind::Buy => "buy",
            TradeKind::Sell => "sell",
            TradeKind::Transfer => "transfer",
            TradeKind::Receive => "receive",
        };
        let key = format!("demo:trade:{}:{}:{kind}", plan.after_days, plan.symbol);
        let done = trade::record(pool, &books, &prices, owner, &body, Some(&key))
            .await
            .map_err(|refused| anyhow::anyhow!("the demo's {} of {} was refused: {refused}", plan.symbol, day))?;
        if matches!(done, trade::Recorded::New(_)) {
            recorded += 1;
        }
    }

    if austeris_portfolio::repository::snapshots(pool, owner).await?.is_empty() {
        let on = first + Days::new(45);
        let valuation = austeris_portfolio::value::valuation(pool, &books, &prices, owner, Some(on).filter(|on| *on < today), "EUR")
            .await
            .map_err(|error| anyhow::anyhow!("valuing the demo's portfolio: {error}"))?;
        austeris_portfolio::repository::save_snapshot(pool, owner, &valuation, "Six weeks in", None).await?;
    }
    Ok(recorded)
}

/// An account of the household's, found by name or opened.
async fn account(pool: &PgPool, owner: Uuid, kind: AccountKind, name: &str, currency: &str, opening: i64) -> Result<Uuid> {
    match ledger::account_by_name(pool, owner, name).await? {
        Some(found) => Ok(found.id),
        None => Ok(ledger::create_account(pool, owner, kind, name, currency, Decimal::from(opening)).await?.id),
    }
}

/// A value drifting around `level` by up to `swing` of itself, over `period`
/// days, with a little noise - deterministic in the day.
fn wave(day: NaiveDate, level: f64, swing: f64, period: f64) -> Decimal {
    let t = f64::from(day.num_days_from_ce());
    let noise = f64::from(Dice::for_day(day).roll(1_000)) / 1_000.0 - 0.5;
    let value = level * (1.0 + swing * (t * std::f64::consts::TAU / period).sin() + swing * 0.2 * noise);
    // Through a string at four places: the demo's only float, and it stops
    // here - what is stored is a decimal like every other amount (ADR 0004).
    format!("{value:.4}").parse().unwrap_or(Decimal::ONE)
}

/// A small deterministic generator, seeded by the day.
///
/// Not `rand`: the same day must give the same entries on every run and every
/// machine, and a seeded generator from a crate is one version bump away from
/// a different sequence - which here would mean a duplicate day of spending.
struct Dice(u64);

impl Dice {
    fn for_day(day: NaiveDate) -> Self {
        // SplitMix64's constant, so neighbouring days do not start alike.
        Self(u64::from(day.num_days_from_ce().unsigned_abs()).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    /// xorshift64: enough for choosing groceries.
    fn roll(&mut self, below: u32) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        u32::try_from(self.0 % u64::from(below)).unwrap_or(0)
    }

    fn chance(&mut self, percent: u32) -> bool {
        self.roll(100) < percent
    }

    /// An amount between `low` and `high`, in cents.
    fn cents(&mut self, low: u32, high: u32) -> Decimal {
        let cents = low * 100 + self.roll((high - low) * 100);
        Decimal::new(i64::from(cents), 2)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use austeris_common::{Config, db};
    use chrono::{NaiveDate, Utc};
    use rust_decimal::Decimal;
    use sqlx::PgPool;
    use sqlx::migrate::Migrator;

    use super::{Books, Dice, EMAIL, seed, wave};

    const SKIP: &str = "skipped: AUSTERIS_DATABASE_URL is not set";

    /// A schema of this test's own, migrated from empty.
    async fn pool(schema: &str, migrator: &Migrator) -> Option<PgPool> {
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
        austeris_common::migrate::run(&pool, migrator).await.expect("migrating");
        Some(pool)
    }

    async fn books(name: &str) -> Option<Books> {
        Some(Books {
            identity: pool(&format!("test_{name}_identity"), &austeris_identity::MIGRATOR).await?,
            ledger: pool(&format!("test_{name}_ledger"), &austeris_ledger::MIGRATOR).await?,
            market: pool(&format!("test_{name}_market"), &austeris_market::MIGRATOR).await?,
            dashboard: pool(&format!("test_{name}_dashboard"), &austeris_dashboard::MIGRATOR).await?,
            imports: Some(pool(&format!("test_{name}_imports"), &austeris_imports::MIGRATOR).await?),
            portfolio: Some(pool(&format!("test_{name}_portfolio"), &austeris_portfolio::MIGRATOR).await?),
        })
    }

    #[tokio::test]
    async fn a_second_run_finds_the_household_and_posts_nothing_twice() {
        let Some(books) = books("demo_twice").await else { return };

        let first = seed(&books).await.expect("seeding an empty installation");
        assert!(first.created, "the household was not created on an empty installation");
        assert!(first.entries > 100, "four months of a household is more than {} entries", first.entries);

        let second = seed(&books).await.expect("seeding again");
        assert!(!second.created, "a second run created a second household");
        assert_eq!(second.entries, 0, "a second run on the same day posted entries again");
        assert_eq!(first.trades, 16, "four months of investing is sixteen trades, a reward among them");
        assert_eq!(second.trades, 0, "a second run recorded trades again");

        // Every account the demo made has a balance someone would believe: the
        // cash machine keeps cash above zero, the salary keeps the bank there.
        let owner = austeris_identity::routes::person(&books.identity, EMAIL)
            .await
            .expect("reading the household")
            .expect("the household exists");
        let balances = austeris_ledger::repository::balances(&books.ledger, owner, Utc::now().date_naive())
            .await
            .expect("reading balances");
        assert_eq!(balances.len(), 7, "the demo has four accounts and three it invests from");
        for balance in balances.iter().filter(|balance| balance.name != "Cold wallet") {
            assert!(balance.amount > Decimal::ZERO, "{} went below zero: {}", balance.name, balance.amount);
        }

        // What it invested is worth something whole: every position has a
        // price, the exchange's stablecoin a rate, and there is a snapshot to
        // compare with.
        let portfolio = books.portfolio.as_ref().expect("the portfolio");
        let in_process = |pool: &PgPool| austeris_portfolio::services::Local(std::sync::Arc::new(austeris_ledger::grpc::Service::in_process(pool.clone())));
        let prices = austeris_portfolio::services::Local(std::sync::Arc::new(austeris_market::grpc::Service::in_process(books.market.clone())));
        let value = austeris_portfolio::value::valuation(portfolio, &in_process(&books.ledger), &prices, owner, None, "EUR")
            .await
            .expect("valuing");
        assert!(value.unvalued.is_empty(), "the demo's portfolio has no price for {:?}", value.unvalued);
        assert!(value.total > Decimal::ZERO);
        let accounts: Vec<&str> = value.accounts.iter().map(|account| account.name.as_str()).collect();
        assert_eq!(accounts, ["Broker", "Coin exchange", "Cold wallet"]);
        assert_eq!(austeris_portfolio::repository::snapshots(portfolio, owner).await.expect("listing").len(), 1);

        // A run on a later day starts its four months later, and would put
        // every trade a day later: each is found by its key instead. Before
        // the keys, every restart of the stand recorded fifteen more.
        let tomorrow = Utc::now().date_naive() + chrono::Days::new(1);
        let later = super::portfolio(
            &books.ledger,
            &books.market,
            portfolio,
            owner,
            tomorrow - chrono::Days::new(super::DAYS),
            tomorrow,
        )
        .await
        .expect("a run a day later");
        assert_eq!(later, 0, "a run on a later day recorded the trades again");

        // Who it pays, a tag per trip, and nothing held for longer than a bank
        // takes to post it.
        let counterparties = austeris_ledger::repository::counterparties(&books.ledger, owner).await.expect("listing");
        // Eight of the household's own, and the pharmacy its receipt named.
        assert_eq!(counterparties.len(), 9, "{counterparties:?}");
        assert!(counterparties.iter().all(|counterparty| counterparty.default_category_id.is_some()));
        let tags = austeris_ledger::repository::tags(&books.ledger, owner).await.expect("listing");
        assert!(!tags.is_empty() && tags.iter().all(|tag| tag.name.starts_with("trip-")), "{tags:?}");

        // Its buttons, made once: a second run does not add a second set.
        let templates = austeris_ledger::repository::templates(&books.ledger, owner).await.expect("listing");
        let names: Vec<&str> = templates.iter().map(|template| template.name.as_str()).collect();
        assert_eq!(names, ["Groceries", "Dinner out", "Metro", "Rent"]);
        assert!(templates.iter().all(|template| !template.pending), "a demo button records held payments");
        assert_eq!(
            templates.iter().map(|template| template.amount.is_some()).collect::<Vec<_>>(),
            [false, false, true, true]
        );
        let held = austeris_ledger::repository::entries(
            &books.ledger,
            owner,
            &austeris_ledger::repository::EntryFilter {
                status: Some(austeris_ledger::model::EntryStatus::Pending),
                limit: 200,
                ..Default::default()
            },
        )
        .await
        .expect("listing held entries");
        let today = Utc::now().date_naive();
        assert!(
            held.iter().all(|entry| entry.occurred_on + chrono::Days::new(super::HELD_DAYS) > today),
            "a payment stayed held for longer than a bank takes"
        );

        // What the books remember, made once: a receipt on the latest
        // groceries, their description put right, a double in the trash.
        let trash = austeris_ledger::repository::trash(&books.ledger, owner).await.expect("reading the trash");
        assert_eq!(trash.entries.len(), 1, "a second run put a second double in the trash");
        assert_eq!(trash.entries[0].who.module.as_deref(), Some("demo"));
        let shopped = austeris_ledger::repository::entries(
            &books.ledger,
            owner,
            &austeris_ledger::repository::EntryFilter {
                limit: 200,
                ..Default::default()
            },
        )
        .await
        .expect("listing entries");
        // The receipt read in by the imports keeps its file too.
        let receipted: Vec<_> = shopped
            .iter()
            .filter(|entry| !entry.attachments.is_empty() && entry.source.as_deref() == Some(super::SOURCE))
            .collect();
        assert_eq!(receipted.len(), 1);
        assert_eq!(receipted[0].description, "groceries for the week");
        let history = austeris_ledger::repository::history(&books.ledger, owner, receipted[0].id)
            .await
            .expect("reading a history")
            .expect("a history");
        assert_eq!(history.len(), 3, "recorded, the receipt kept, the description put right: {history:#?}");
    }

    /// The screens the web interface has, each with something on it - and what
    /// a person did with it left alone by the next run.
    #[tokio::test]
    async fn no_screen_of_the_demo_is_empty() {
        use austeris_imports::model::State;
        use austeris_ledger::repository as ledger;

        let Some(books) = books("demo_screens").await else { return };
        seed(&books).await.expect("seeding");
        let owner = austeris_identity::routes::person(&books.identity, EMAIL)
            .await
            .expect("reading the household")
            .expect("the household exists");
        let today = Utc::now().date_naive();

        // Entries: two to sort.
        assert_eq!(ledger::unsorted_count(&books.ledger, owner).await.expect("counting"), 2);

        // Accounts: one that agrees with its bank, and a wallet that was
        // short, with the difference in the books - and both still agree.
        let balances = ledger::balances(&books.ledger, owner, today).await.expect("balances");
        let mut differences = Vec::new();
        for name in ["Everyday", "Cash"] {
            let account = balances.iter().find(|balance| balance.name == name).expect("the account").account_id;
            let known = ledger::reconciliations(&books.ledger, owner, account)
                .await
                .expect("reading")
                .expect("an account");
            assert_eq!(known.len(), 1, "{name}: {known:?}");
            differences.push(known[0].difference);
            let off_by = balances
                .iter()
                .find(|balance| balance.name == name)
                .and_then(|balance| balance.reconciled.as_ref());
            assert_eq!(off_by.map(|reconciled| reconciled.off_by), Some(Decimal::ZERO), "{name}");
        }
        assert_eq!(differences, [Decimal::ZERO, Decimal::new(-340, 2)]);

        // The first screen: a payday ahead, two bills before it, and a last
        // look to say what changed since.
        let payday = |pool: PgPool| async move { austeris_dashboard::repository::payday(&pool, owner).await.expect("reading") };
        let plan = payday(books.dashboard.clone()).await.expect("a payday");
        assert!(plan.on_date > today && plan.on_date <= today + chrono::Days::new(31), "{plan:?}");
        let bills = austeris_dashboard::repository::bills(&books.dashboard, owner).await.expect("bills");
        assert_eq!(bills.len(), 2);
        assert!(bills.iter().all(|bill| bill.due_on >= today && bill.due_on <= plan.on_date), "{bills:?}");
        let looked = austeris_dashboard::repository::previous_visit(&books.dashboard, owner, today)
            .await
            .expect("visits");
        assert_eq!(looked, Some(today - chrono::Days::new(7)));

        // Import: one receipt in the books, one waiting for an account.
        let imports = books.imports.as_ref().expect("the imports");
        let listed = |limit| austeris_imports::repository::Filter { limit, ..Default::default() };
        let documents = austeris_imports::repository::documents(imports, owner, listed(10)).await.expect("listing");
        let mut states: Vec<State> = documents.iter().map(austeris_imports::repository::Stored::state).collect();
        states.sort_by_key(|state| *state == State::Waiting);
        assert_eq!(states, [State::Booked, State::Waiting], "{documents:?}");

        // Once the payday has passed it is said again, with its bills; and
        // nothing else is made a second time.
        let later = plan.on_date + chrono::Days::new(1);
        super::until_payday(&books.dashboard, owner, later).await.expect("a run after payday");
        assert!(payday(books.dashboard.clone()).await.is_some_and(|next| next.on_date > later));
        assert_eq!(austeris_dashboard::repository::bills(&books.dashboard, owner).await.expect("bills").len(), 2);
        seed(&books).await.expect("seeding again");
        assert_eq!(ledger::unsorted_count(&books.ledger, owner).await.expect("counting"), 2);
        assert_eq!(
            austeris_imports::repository::documents(imports, owner, listed(10))
                .await
                .expect("listing")
                .len(),
            2
        );

        // What a person says is not argued with.
        let theirs = austeris_dashboard::repository::PaydayPlan {
            on_date: today,
            amount: None,
            currency: None,
        };
        austeris_dashboard::repository::set_payday(&books.dashboard, owner, &theirs)
            .await
            .expect("saying a payday");
        super::until_payday(&books.dashboard, owner, today + chrono::Days::new(2))
            .await
            .expect("a run after it");
        assert_eq!(payday(books.dashboard.clone()).await, Some(theirs));
    }

    #[tokio::test]
    async fn a_restart_posts_the_demos_own_holds_and_no_one_elses() {
        use austeris_ledger::model::EntryStatus;
        use austeris_ledger::repository::{self as ledger, NewEntry, NewLine, Side};

        let Some(books) = books("demo_holds").await else { return };
        seed(&books).await.expect("seeding");
        let owner = austeris_identity::routes::person(&books.identity, EMAIL)
            .await
            .expect("reading the household")
            .expect("the household exists");
        let account = ledger::accounts(&books.ledger, owner).await.expect("listing")[0].clone();
        let category = ledger::categories(&books.ledger, owner)
            .await
            .expect("listing")
            .into_iter()
            .find(|category| category.flow == austeris_ledger::model::Flow::Expense)
            .expect("an expense category");

        // Someone looking around records a payment the bank has not posted,
        // well before the days a bank takes - as a receipt read in from
        // another currency is held.
        let long_ago = Utc::now().date_naive() - chrono::Days::new(super::HELD_DAYS + 5);
        let line = |side, amount: i64| NewLine {
            side,
            amount: Decimal::from(amount),
            currency: account.currency.clone(),
            note: String::new(),
        };
        let theirs = ledger::post_entry(
            &books.ledger,
            owner,
            &austeris_common::Actor::Person(owner),
            &NewEntry {
                occurred_on: long_ago,
                description: "their own hold".to_owned(),
                pending: true,
                lines: vec![line(Side::Account(account.id), -10), line(Side::Category(category.id), 10)],
                ..NewEntry::default()
            },
        )
        .await
        .expect("recording a hold");

        seed(&books).await.expect("seeding again");
        let after = ledger::entry(&books.ledger, owner, theirs.entry.id).await.expect("reading").expect("the entry");
        assert_eq!(after.status, EntryStatus::Pending, "a restart posted a hold the demo did not make");
    }

    #[test]
    fn the_receipt_is_a_pdf_whose_table_points_at_its_objects() {
        let pdf = super::receipt("Corner Grocer", day(7), Decimal::new(4520, 2), "EUR");
        assert_eq!(austeris_ledger::attachment::media_type(&pdf), Some("application/pdf"));
        let text = String::from_utf8(pdf).expect("ascii");
        let table = &text[text.find("xref\n").expect("a table")..];
        let offsets: Vec<usize> = table
            .lines()
            .skip(3)
            .take_while(|line| line.ends_with(" n "))
            .map(|line| line[..10].parse().expect("an offset"))
            .collect();
        assert_eq!(offsets.len(), 5);
        for (number, offset) in offsets.into_iter().enumerate() {
            assert!(
                text[offset..].starts_with(&format!("{} 0 obj", number + 1)),
                "object {} is not at {offset}",
                number + 1
            );
        }
        let start: usize = text
            .rsplit("startxref\n")
            .next()
            .and_then(|tail| tail.lines().next())
            .and_then(|line| line.parse().ok())
            .expect("a start");
        assert!(text[start..].starts_with("xref\n"));
        assert!(text.contains("(TOTAL EUR            45.20) Tj"), "{text}");
    }

    #[tokio::test]
    async fn a_real_person_on_the_installation_stops_the_demo() {
        // The demo writes shared prices; on an installation with real books
        // they would be taken for real ones.
        let Some(books) = books("demo_refuses").await else { return };
        austeris_identity::routes::create_person(&books.identity, "someone@example.org", "a real password")
            .await
            .expect("creating a person");

        let refused = seed(&books).await.expect_err("the demo ran beside a real person");
        assert!(refused.to_string().contains("not the demo's"), "{refused}");

        let instruments = austeris_market::repository::instruments(&books.market).await.expect("reading instruments");
        assert!(instruments.is_empty(), "the refusal came after prices were written");
    }

    fn day(d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 9, d).unwrap()
    }

    #[test]
    fn the_same_day_rolls_the_same_dice() {
        // What makes a second run idempotent: the entries of a day are keyed by
        // the day, so they must also be decided by it.
        let mut a = Dice::for_day(day(7));
        let mut b = Dice::for_day(day(7));
        let rolls = |dice: &mut Dice| (0..20).map(|_| dice.roll(1000)).collect::<Vec<_>>();
        assert_eq!(rolls(&mut a), rolls(&mut b));

        let mut c = Dice::for_day(day(8));
        assert_ne!(rolls(&mut Dice::for_day(day(7))), rolls(&mut c), "neighbouring days roll alike");
    }

    #[test]
    fn amounts_stay_in_their_range_and_in_cents() {
        let mut dice = Dice::for_day(day(1));
        for _ in 0..1000 {
            let amount = dice.cents(18, 115);
            assert!(amount >= Decimal::from(18) && amount < Decimal::from(115), "{amount}");
            assert!(amount.scale() <= 2);
        }
    }

    #[test]
    fn a_price_is_positive_and_near_its_level() {
        for d in 1..=30 {
            let price = wave(day(d), 100.0, 0.1, 30.0);
            assert!(price > Decimal::from(85) && price < Decimal::from(115), "{price}");
        }
    }
}
