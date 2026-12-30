//! The `add`, `exchange`, `pending`, `clear` and `login` subcommands:
//! recording from a terminal.
//!
//! `austeris add "45000 food lunch"` is the fastest way there is to record an
//! expense, and it is the point of the one-line form - a ledger someone keeps
//! is one where recording a coffee costs a sentence.
//!
//! The line is *not* parsed here. It goes to the running installation as text,
//! and the ledger's own parser reads it: the terminal, the web page and the
//! phone must agree on what `45000 food from cash lunch` means, and three
//! parsers agreeing is three parsers that will one day disagree.
//!
//! Nor does this touch the database. It calls the gateway like any other
//! client, because the gateway is the only public surface (ADR 0001) and a CLI
//! with its own pool would be a second way into the books, with its own copy of
//! every rule about whose account is whose.

use anyhow::{Context, Result, bail};
use austeris_common::Code;
use std::path::PathBuf;

/// Arguments to `austeris add`.
#[derive(Debug, clap::Args)]
pub struct AddArgs {
    /// The entry, as you would say it: `45000 food lunch`.
    ///
    /// Taken as several words rather than one quoted argument, so both
    /// `austeris add 45000 food lunch` and `austeris add "45000 food lunch"`
    /// work - a person typing quickly should not have to think about quoting.
    #[arg(required = true, num_args = 1..)]
    pub words: Vec<String>,

    /// The day it happened, as `YYYY-MM-DD`. Today when omitted.
    #[arg(long, value_name = "DATE")]
    pub on: Option<String>,

    /// The country it happened in, as its ISO 3166-1 code: `PY`, `BR`.
    #[arg(long, value_name = "CODE")]
    pub country: Option<String>,

    /// The city it happened in; needs `--country`.
    #[arg(long, value_name = "NAME", requires = "country")]
    pub city: Option<String>,

    /// Record it even though the same entry was recorded a moment ago: this
    /// is a second one, not the first typed twice.
    #[arg(long)]
    pub again: bool,
}

/// Arguments to `austeris clear`.
#[derive(Debug, clap::Args)]
pub struct ClearArgs {
    /// The held entry, by the start of its id as `austeris pending` prints it.
    #[arg(value_name = "ID")]
    pub id: String,

    /// What the account actually moved by, when the bank posted another
    /// amount than was held.
    #[arg(value_name = "AMOUNT")]
    pub amount: Option<String>,

    /// The day the bank posted it, as `YYYY-MM-DD`. Today when omitted.
    #[arg(long, value_name = "DATE")]
    pub on: Option<String>,
}

/// Arguments to `austeris exchange`.
#[derive(Debug, clap::Args)]
pub struct ExchangeArgs {
    /// How much you handed over, in the currency of the account it left.
    #[arg(value_name = "GIVEN")]
    pub given: String,
    /// The account it left, by name.
    #[arg(value_name = "FROM")]
    pub from: String,
    /// How much you received, in the currency of the account it went into.
    #[arg(value_name = "GOT")]
    pub got: String,
    /// The account it went into, by name.
    #[arg(value_name = "TO")]
    pub to: String,

    /// The day it happened, as `YYYY-MM-DD`. Today when omitted.
    #[arg(long, value_name = "DATE")]
    pub on: Option<String>,

    /// What to call it: the exchange office, the bank.
    #[arg(long)]
    pub note: Option<String>,

    /// Record it even though the same exchange was recorded a moment ago.
    #[arg(long)]
    pub again: bool,
}

/// Arguments to `austeris login`.
#[derive(Debug, clap::Args)]
pub struct LoginArgs {
    /// The address to sign in as.
    #[arg(long)]
    pub email: String,

    /// The password. Read from the terminal when omitted, so it does not land
    /// in the shell's history or in `ps`.
    #[arg(long)]
    pub password: Option<String>,
}

/// Signs in and keeps the session for `add` to use.
///
/// # Errors
///
/// Returns an error when the installation cannot be reached, the credentials
/// are refused, or the session cannot be stored.
pub async fn login(args: &LoginArgs) -> Result<()> {
    let password = match &args.password {
        Some(password) => password.clone(),
        None => rpassword::prompt_password("password: ").context("reading the password")?,
    };

    let client = austeris_common::http::client();
    let response = client
        .post(format!("{}/api/v1/auth/login", base_url()))
        .json(&serde_json::json!({ "email": args.email, "password": password }))
        .send()
        .await
        .with_context(|| format!("reaching austeris at {}", base_url()))?;

    if !response.status().is_success() {
        bail!("{}", message_from(response).await);
    }

    // The cookie the server set is the session; it is stored rather than the
    // password, so this file being read gives an attacker something the owner
    // can revoke with `logout-everywhere`.
    let cookie = response
        .headers()
        .get(reqwest::header::SET_COOKIE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .context("the installation did not set a session cookie")?
        .to_owned();

    store_session(&cookie)?;
    println!("Signed in as {}. The session is kept in {}.", args.email, session_path()?.display());
    Ok(())
}

/// Records an entry from one typed line.
///
/// # Errors
///
/// Returns an error when there is no session, the installation cannot be
/// reached, or it refuses the line.
pub async fn add(args: &AddArgs) -> Result<()> {
    let session = read_session()?;
    let text = args.words.join(" ");

    let mut body = serde_json::json!({ "text": text, "occurred_on": day(args.on.as_deref()), "allow_duplicate": args.again });
    if let Some(country) = &args.country {
        body["place"] = serde_json::json!({ "country": country, "city": args.city });
    }

    let response = austeris_common::http::client()
        .post(format!("{}/api/v1/ledger/entries/quick", base_url()))
        .header(reqwest::header::COOKIE, session)
        .json(&body)
        .send()
        .await
        .with_context(|| format!("reaching austeris at {}", base_url()))?;
    // The message is the ledger's own - "you have no category called
    // `yachts`", "say which account" - and it is what the person needs.
    let response = answered(response).await?;

    let recorded: Recorded = response.json().await.context("reading the entry back")?;
    println!("{}", describe(&recorded.entry));
    if recorded.entry.is_unsorted() {
        println!("  {UNSORTED}");
    }
    if let Some(conversion) = &recorded.conversion {
        println!("  {}", describe_conversion(conversion));
    }
    // Said the first time, so a mistyped name is noticed now rather than in a
    // report a month later.
    if let Some(counterparty) = &recorded.new_counterparty {
        println!("  new counterparty {}, typed as @{}", counterparty.name, counterparty.key);
    }
    for tag in &recorded.new_tags {
        println!("  new tag #{tag}");
    }
    Ok(())
}

/// What is said about a draft: a line that named no category is recorded all
/// the same, and only the web interface can say later what it was for.
const UNSORTED: &str = "a draft: the line does not say what the money was for. Sort it in the web interface, under Entries - Unsorted";

/// Lists the payments still held, oldest first, with the ids `clear` takes.
///
/// # Errors
///
/// Returns an error when there is no session, or the installation cannot be
/// reached or refuses.
pub async fn pending() -> Result<()> {
    let mut held = held_entries(&read_session()?).await?;
    if held.is_empty() {
        println!("Nothing is held.");
        return Ok(());
    }
    held.reverse();
    for entry in &held {
        println!("{}  {}", short_id(&entry.id), describe_held(entry));
    }
    Ok(())
}

/// Posts a held payment, for the amount the bank took when that was another.
///
/// # Errors
///
/// Returns an error when there is no session, the id matches no held entry or
/// more than one, the amount is not one, or the installation refuses.
pub async fn clear(args: &ClearArgs) -> Result<()> {
    let session = read_session()?;
    let held = held_entries(&session).await?;
    let entry = held_by_prefix(&held, &args.id)?;

    let mut body = serde_json::json!({});
    if let Some(amount) = &args.amount {
        // The ledger's own reading of an amount, as for `exchange`.
        let amount = austeris_ledger::parse::amount(amount).with_context(|| format!("`{amount}` is not an amount"))?;
        body["amount"] = serde_json::Value::String(amount.to_string());
    }
    body["on"] = serde_json::Value::String(day(args.on.as_deref()));

    let response = austeris_common::http::client()
        .post(format!("{}/api/v1/ledger/entries/{}/clear", base_url(), entry.id))
        .header(reqwest::header::COOKIE, &session)
        .json(&body)
        .send()
        .await
        .with_context(|| format!("reaching austeris at {}", base_url()))?;
    let response = answered(response).await?;

    let recorded: Recorded = response.json().await.context("reading the entry back")?;
    println!("{}", describe_posted(&recorded.entry));
    if let Some(conversion) = &recorded.conversion {
        println!("  {}", describe_conversion(conversion));
    }
    Ok(())
}

/// Every held entry, newest first, as the ledger lists them.
async fn held_entries(session: &str) -> Result<Vec<Entry>> {
    let response = austeris_common::http::client()
        .get(format!("{}/api/v1/ledger/entries", base_url()))
        .query(&[("status", "pending"), ("limit", "200")])
        .header(reqwest::header::COOKIE, session)
        .send()
        .await
        .with_context(|| format!("reaching austeris at {}", base_url()))?;
    answered(response).await?.json().await.context("reading the held entries")
}

/// The one held entry whose id starts with what was typed.
fn held_by_prefix<'a>(held: &'a [Entry], typed: &str) -> Result<&'a Entry> {
    let typed = typed.trim().to_lowercase();
    if typed.is_empty() {
        bail!("say which entry, by the start of its id as `austeris pending` prints it");
    }
    let found: Vec<&Entry> = held.iter().filter(|entry| entry.id.starts_with(&typed)).collect();
    match found.as_slice() {
        [only] => Ok(only),
        [] => bail!("no held entry's id starts with `{typed}`; `austeris pending` lists them"),
        // Posting the wrong one of two moves money that is still held.
        several => bail!("`{typed}` starts the ids of {} held entries; type more of it", several.len()),
    }
}

/// The start of an id, long enough to tell one held entry from another.
fn short_id(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}

/// A response that answered, or the reason it did not, as the person needs it.
pub(crate) async fn answered(response: reqwest::Response) -> Result<reqwest::Response> {
    if response.status() == reqwest::StatusCode::UNAUTHORIZED {
        bail!("that session is no longer good; run `austeris login` again");
    }
    if !response.status().is_success() {
        bail!("{}", message_from(response).await);
    }
    Ok(response)
}

/// Records money changed from one account's currency into another's.
///
/// The accounts are named the way `add` names them, and matched the way the
/// ledger matches a name: the whole name, in any case.
///
/// # Errors
///
/// Returns an error when there is no session, when an amount is not one, when
/// an account name matches nothing, or when the installation refuses the
/// exchange.
pub async fn exchange(args: &ExchangeArgs) -> Result<()> {
    let session = read_session()?;
    // The ledger's own reading of an amount, so `600.000` means here what it
    // means in a typed line.
    let amount = |text: &str| austeris_ledger::parse::amount(text).with_context(|| format!("`{text}` is not an amount"));
    let (given, got) = (amount(&args.given)?, amount(&args.got)?);

    let client = austeris_common::http::client();
    let response = client
        .get(format!("{}/api/v1/ledger/accounts", base_url()))
        .header(reqwest::header::COOKIE, &session)
        .send()
        .await
        .with_context(|| format!("reaching austeris at {}", base_url()))?;
    if response.status() == reqwest::StatusCode::UNAUTHORIZED {
        bail!("that session is no longer good; run `austeris login` again");
    }
    if !response.status().is_success() {
        bail!("{}", message_from(response).await);
    }
    let accounts: Vec<Account> = response.json().await.context("reading the accounts")?;
    let (from, to) = (named(&accounts, &args.from)?, named(&accounts, &args.to)?);

    let body = serde_json::json!({
        "from_account": from.id,
        "given": given.to_string(),
        "to_account": to.id,
        "got": got.to_string(),
        "description": args.note.clone().unwrap_or_default(),
        "occurred_on": day(args.on.as_deref()),
        "allow_duplicate": args.again,
    });

    let response = client
        .post(format!("{}/api/v1/ledger/exchanges", base_url()))
        .header(reqwest::header::COOKIE, &session)
        .json(&body)
        .send()
        .await
        .with_context(|| format!("reaching austeris at {}", base_url()))?;
    if !response.status().is_success() {
        bail!("{}", message_from(response).await);
    }

    let recorded: Recorded = response.json().await.context("reading the exchange back")?;
    println!(
        "Exchanged {} {} from {} for {} {} into {} on {}",
        trim_zeros(&given.to_string()),
        from.currency,
        from.name,
        trim_zeros(&got.to_string()),
        to.currency,
        to.name,
        recorded.entry.occurred_on
    );
    if let Some(conversion) = &recorded.conversion {
        println!("  {}", describe_conversion(conversion));
    }
    Ok(())
}

/// Just enough of an account to name it and say its currency.
#[derive(Debug, serde::Deserialize)]
pub(crate) struct Account {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) currency: String,
}

/// The account a name refers to: the whole name, in any case - the rule the
/// ledger applies to `from cash` in a typed line.
pub(crate) fn named<'a>(accounts: &'a [Account], name: &str) -> Result<&'a Account> {
    accounts.iter().find(|account| account.name.eq_ignore_ascii_case(name.trim())).with_context(|| {
        format!(
            "you have no account called `{name}`; you have {}",
            accounts.iter().map(|account| account.name.as_str()).collect::<Vec<_>>().join(", ")
        )
    })
}

/// What the installation answers after recording: the entry, the conversion
/// when money changed currency, and whatever the line named for the first time.
#[derive(Debug, serde::Deserialize)]
struct Recorded {
    entry: Entry,
    conversion: Option<Conversion>,
    new_counterparty: Option<NewCounterparty>,
    #[serde(default)]
    new_tags: Vec<String>,
}

/// Just enough of a counterparty to say how it is typed.
#[derive(Debug, serde::Deserialize)]
struct NewCounterparty {
    name: String,
    key: String,
}

/// Just enough of a conversion to say what it cost.
#[derive(Debug, serde::Deserialize)]
struct Conversion {
    deal: Deal,
    reference: Option<Reference>,
    fee: Option<Money>,
    no_fee: Option<String>,
}

#[derive(Debug, serde::Deserialize)]
struct Deal {
    base: String,
    quote: String,
    rate: String,
}

#[derive(Debug, serde::Deserialize)]
struct Reference {
    base_currency: String,
    quote_currency: String,
    rate: String,
    on_date: String,
    source: String,
    age_days: i64,
    stale: bool,
}

#[derive(Debug, serde::Deserialize)]
struct Money {
    amount: String,
    currency: String,
}

/// One line on what a conversion cost: the deal's rate, the day's rate it was
/// measured against and how old that was, and the fee.
fn describe_conversion(conversion: &Conversion) -> String {
    let deal = &conversion.deal;
    let mut said = vec![format!("at {} {} per {}", trim_zeros(&deal.rate), deal.quote, deal.base)];

    if let Some(reference) = &conversion.reference {
        let age = match reference.age_days {
            0 => String::new(),
            1 => ", a day old".to_owned(),
            days => format!(", {days} days old"),
        };
        let stale = if reference.stale { " - stale" } else { "" };
        said.push(format!(
            "the day's rate was {} {} per {} ({}, {}{age}{stale})",
            trim_zeros(&reference.rate),
            reference.quote_currency,
            reference.base_currency,
            reference.source,
            reference.on_date
        ));
    }

    match (&conversion.fee, conversion.no_fee.as_deref()) {
        (Some(fee), _) => match fee.amount.strip_prefix('-') {
            Some(gained) => said.push(format!("{} {} better than it", trim_zeros(gained), fee.currency)),
            None => said.push(format!("the exchange kept {} {}", trim_zeros(&fee.amount), fee.currency)),
        },
        (None, Some("no_reference")) => said.push("no rate for the day is known, so no fee was measured".to_owned()),
        (None, Some("stale_reference")) => said.push("that rate is too old to measure a fee against".to_owned()),
        (None, _) => {}
    }
    said.join("; ")
}

/// Just enough of an entry to say what was recorded.
///
/// Deliberately not the ledger's own type: this is a client of an HTTP API, and
/// sharing a struct across that boundary would make a change to the service's
/// internals a compile error here rather than a versioned change to a contract.
/// The amount reader above is the exception, because it is not a type of the
/// contract but the one reading of `1.500,50` every surface has to agree on.
#[derive(Debug, serde::Deserialize)]
struct Entry {
    #[serde(default)]
    id: String,
    occurred_on: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    cleared_on: Option<String>,
    description: String,
    #[serde(default)]
    counterparty: Option<Named>,
    #[serde(default)]
    tags: Vec<String>,
    lines: Vec<Line>,
}

impl Entry {
    /// A draft: money recorded before it was said what it was for.
    fn is_unsorted(&self) -> bool {
        self.lines.iter().any(|line| line.side == "unsorted")
    }
}

#[derive(Debug, serde::Deserialize)]
struct Named {
    name: String,
}

#[derive(Debug, serde::Deserialize)]
struct Line {
    #[serde(default)]
    side: String,
    account_id: Option<String>,
    amount: String,
    currency: String,
}

/// One line saying what was recorded, for someone who typed one line.
fn describe(entry: &Entry) -> String {
    // The account's side is the money that actually moved; its sign says which
    // way, and printing it back is how a person sees the line was understood.
    let moved = entry
        .lines
        .iter()
        .find(|line| line.account_id.is_some())
        .map_or_else(|| "?".to_owned(), |line| format!("{} {}", trim_zeros(&line.amount), line.currency));

    format!("Recorded {} on {}{}", moved, entry.occurred_on, said_about(entry))
}

/// A held entry as `pending` lists it: when, how much, and what it was.
fn describe_held(entry: &Entry) -> String {
    describe(entry).trim_start_matches("Recorded ").replace(" (held)", "")
}

/// A held entry once posted: the day the bank posted it, beside the day it
/// was made, because those are the two dates a statement and a receipt carry.
fn describe_posted(entry: &Entry) -> String {
    let posted = entry.cleared_on.as_deref().unwrap_or("?");
    let made = describe(entry);
    let rest = made.trim_start_matches("Recorded ");
    match rest.split_once(&format!(" on {}", entry.occurred_on)) {
        Some((moved, said)) => format!("Posted {moved} on {posted}, made on {}{said}", entry.occurred_on),
        None => format!("Posted {rest}"),
    }
}

/// What an entry says about itself, written the way a line says it: `@who`,
/// `#tags`, whether it is held, and the note.
fn said_about(entry: &Entry) -> String {
    let mut said = String::new();
    if let Some(counterparty) = &entry.counterparty {
        said.push_str(" @");
        said.push_str(&counterparty.name);
    }
    for tag in &entry.tags {
        said.push_str(" #");
        said.push_str(tag);
    }
    if entry.status == "pending" {
        said.push_str(" (held)");
    }
    if !entry.description.is_empty() {
        said.push_str(" - ");
        said.push_str(&entry.description);
    }
    said
}

/// Drops the trailing zeros a `NUMERIC(38, 18)` comes back with.
///
/// Only for printing. The value keeps every digit everywhere else - this is the
/// one place a person reads it, and `-45000.000000000000000000` is not how
/// anyone says forty-five thousand.
pub(crate) fn trim_zeros(amount: &str) -> String {
    if !amount.contains('.') {
        return amount.to_owned();
    }
    let trimmed = amount.trim_end_matches('0').trim_end_matches('.');
    // "-0.000000000000000000" trims to "-0", and negative zero is not a thing
    // anyone is shown. The empty and bare-minus cases cannot arise from a
    // well-formed amount, but a zero of any spelling prints as one.
    match trimmed {
        "" | "-" | "-0" => "0".to_owned(),
        kept => kept.to_owned(),
    }
}

/// What the installation said went wrong.
pub(crate) async fn message_from(response: reqwest::Response) -> String {
    let status = response.status();
    let Ok(body) = response.text().await else {
        return format!("austeris answered {status}");
    };

    // The shared error body carries a message meant for a person; anything else
    // is shown as it came, rather than swallowed.
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&body) else {
        return format!("austeris answered {status}: {body}");
    };
    said_in_a_terminal(&json).unwrap_or_else(|| format!("austeris answered {status}: {body}"))
}

/// The error body's sentence, as a terminal says it.
///
/// The server's message names the API's field; here the answer is a flag, so
/// an error that carries a code this command knows is said in its own words.
fn said_in_a_terminal(json: &serde_json::Value) -> Option<String> {
    if json["code"].as_str() == Some(Code::PossibleDuplicate.as_str()) {
        let seconds = json["params"]["seconds"].as_i64().unwrap_or_default();
        return Some(format!(
            "the same entry was recorded {seconds} seconds ago - typed twice? If this is a second one, run it again with --again"
        ));
    }
    json.get("message").and_then(|message| message.as_str().map(ToOwned::to_owned))
}

/// The day a command records on: the one it was given, else today on this
/// machine.
///
/// The person's today rather than the server's: the server reckons days in
/// UTC, and a lunch typed in Asunción after nine in the evening would land on
/// tomorrow.
pub(crate) fn day(given: Option<&str>) -> String {
    given.map_or_else(|| chrono::Local::now().date_naive().to_string(), ToOwned::to_owned)
}

/// Where this installation is.
pub(crate) fn base_url() -> String {
    std::env::var("AUSTERIS_URL").unwrap_or_else(|_| "http://127.0.0.1:8084".to_owned())
}

/// Where the session is kept.
///
/// Under the user's own data directory rather than beside the binary: several
/// people share a machine, and a session is one person's.
fn session_path() -> Result<PathBuf> {
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state")))
    }
    .context("no directory to keep the session in; set APPDATA or HOME")?;

    Ok(base.join("austeris").join("session"))
}

/// Writes the session where only its owner can read it.
fn store_session(cookie: &str) -> Result<()> {
    let path = session_path()?;
    std::fs::create_dir_all(path.parent().context("the session path has no directory")?).context("creating the session directory")?;
    std::fs::write(&path, cookie).with_context(|| format!("writing {}", path.display()))?;

    // A session token readable by every account on the machine is a session
    // token anyone on the machine has. Windows has no mode bits; there the
    // directory's own ACL is what protects it.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).context("restricting the session file")?;
    }

    Ok(())
}

/// Reads the stored session.
pub(crate) fn read_session() -> Result<String> {
    let path = session_path()?;
    match std::fs::read_to_string(&path) {
        Ok(cookie) if !cookie.trim().is_empty() => Ok(cookie.trim().to_owned()),
        // Not signed in is the ordinary state on a fresh machine, and saying
        // what to do about it beats an io error nobody can act on.
        _ => bail!("not signed in; run `austeris login --email you@example.com`"),
    }
}

#[cfg(test)]
mod tests {
    use super::{Conversion, Deal, Entry, Line, Money, Named, Reference, describe, describe_conversion, held_by_prefix, trim_zeros};

    fn entry(description: &str, lines: Vec<Line>) -> Entry {
        Entry {
            id: String::new(),
            occurred_on: "2026-09-17".to_owned(),
            status: "cleared".to_owned(),
            cleared_on: None,
            description: description.to_owned(),
            counterparty: None,
            tags: Vec::new(),
            lines,
        }
    }

    fn paid(amount: &str) -> Line {
        Line {
            side: "account".to_owned(),
            account_id: Some("a".to_owned()),
            amount: amount.to_owned(),
            currency: "PYG".to_owned(),
        }
    }

    /// The other side of a payment, as the ledger attributes it.
    fn on(side: &str, amount: &str) -> Line {
        Line {
            side: side.to_owned(),
            account_id: None,
            ..paid(amount)
        }
    }

    #[test]
    fn a_draft_is_told_from_an_entry_that_says_what_it_was_for() {
        assert!(entry("", vec![paid("-55"), on("unsorted", "55")]).is_unsorted());
        assert!(!entry("lunch", vec![paid("-55"), on("category", "55")]).is_unsorted());
        // Money between two accounts has no category to be missing.
        assert!(!entry("", vec![paid("-55"), paid("55")]).is_unsorted());
    }

    fn conversion(fee: Option<&str>, no_fee: Option<&str>, stale: bool) -> Conversion {
        Conversion {
            deal: Deal {
                base: "USD".to_owned(),
                quote: "PYG".to_owned(),
                rate: "5965.000000000000000000".to_owned(),
            },
            reference: Some(Reference {
                base_currency: "USD".to_owned(),
                quote_currency: "PYG".to_owned(),
                rate: "5900.280000000000000000".to_owned(),
                on_date: "2026-09-24".to_owned(),
                source: "bcp".to_owned(),
                age_days: if stale { 9 } else { 1 },
                stale,
            }),
            fee: fee.map(|amount| Money {
                amount: amount.to_owned(),
                currency: "PYG".to_owned(),
            }),
            no_fee: no_fee.map(ToOwned::to_owned),
        }
    }

    #[test]
    fn a_conversion_says_its_rate_the_days_rate_and_what_was_kept() {
        assert_eq!(
            describe_conversion(&conversion(Some("647"), None, false)),
            "at 5965 PYG per USD; the day's rate was 5900.28 PYG per USD (bcp, 2026-09-24, a day old); the exchange kept 647 PYG"
        );
    }

    #[test]
    fn a_stale_rate_is_called_stale_where_it_is_printed() {
        let said = describe_conversion(&conversion(None, Some("stale_reference"), true));
        assert!(said.contains("9 days old - stale"), "{said}");
        assert!(said.contains("too old to measure a fee"), "{said}");
    }

    #[test]
    fn a_deal_better_than_the_days_rate_is_not_printed_as_a_negative_fee() {
        let said = describe_conversion(&conversion(Some("-1003"), None, false));
        assert!(said.ends_with("1003 PYG better than it"), "{said}");
    }

    #[test]
    fn a_stored_amount_is_printed_the_way_a_person_says_it() {
        // `NUMERIC(38, 18)` hands back the scale it stores at. That is right in
        // the API, where a client may need every digit, and wrong in a terminal.
        assert_eq!(trim_zeros("-45000.000000000000000000"), "-45000");
        assert_eq!(trim_zeros("0.123456789012345678"), "0.123456789012345678");
        assert_eq!(trim_zeros("1.500000000000000000"), "1.5");
        assert_eq!(trim_zeros("45000"), "45000");
    }

    #[test]
    fn trimming_never_turns_an_amount_into_nothing() {
        // A value that is all zeros must not print as an empty string or a
        // bare minus sign.
        assert_eq!(trim_zeros("0.000000000000000000"), "0");
        assert_eq!(trim_zeros("-0.000000000000000000"), "0");
    }

    #[test]
    fn what_is_printed_back_is_the_money_that_moved() {
        // The account's side, not the category's: its sign is what tells the
        // person the line was read the way they meant it.
        let entry = entry("lunch", vec![paid("-45000.000000000000000000"), on("category", "45000.000000000000000000")]);
        assert_eq!(describe(&entry), "Recorded -45000 PYG on 2026-09-17 - lunch");
    }

    #[test]
    fn what_is_printed_back_says_who_which_tags_and_whether_it_is_held() {
        // The way the line said it, so the person sees it was read as meant.
        let mut held = entry("lunch", vec![paid("-45000")]);
        held.counterparty = Some(Named { name: "Casa Rica".to_owned() });
        held.tags = vec!["holiday".to_owned()];
        held.status = "pending".to_owned();
        assert_eq!(describe(&held), "Recorded -45000 PYG on 2026-09-17 @Casa Rica #holiday (held) - lunch");
    }

    #[test]
    fn a_posted_payment_says_when_it_posted_and_when_it_was_made() {
        let mut posted = entry("lunch", vec![paid("-47500")]);
        posted.cleared_on = Some("2026-09-19".to_owned());
        assert_eq!(super::describe_posted(&posted), "Posted -47500 PYG on 2026-09-19, made on 2026-09-17 - lunch");
    }

    #[test]
    fn a_held_entry_is_named_by_the_start_of_its_id_and_never_guessed() {
        let held = |id: &str| Entry {
            id: id.to_owned(),
            ..entry("", vec![paid("-1")])
        };
        let list = [held("3f2a0000-aaaa"), held("3f2b0000-bbbb")];
        assert_eq!(held_by_prefix(&list, "3F2A").expect("one").id, "3f2a0000-aaaa");
        // Two match: posting the wrong one moves money still held.
        assert!(held_by_prefix(&list, "3f2").is_err());
        assert!(held_by_prefix(&list, "9").is_err());
        assert!(held_by_prefix(&list, " ").is_err());
    }

    #[test]
    fn a_second_press_is_answered_with_the_flag_that_records_it_anyway() {
        let refused = serde_json::json!({
            "status": 409,
            "message": "send it again with `allow_duplicate`",
            "code": "entry.possible_duplicate",
            "params": { "entry_id": "3f2a", "seconds": 4 }
        });
        let said = super::said_in_a_terminal(&refused).expect("a sentence");
        assert!(said.contains("4 seconds ago") && said.contains("--again"), "{said}");
        assert!(!said.contains("allow_duplicate"), "the API's field reached a terminal: {said}");

        // Any other error is the server's own sentence.
        let other = serde_json::json!({ "message": "you have no category called `yachts`" });
        assert_eq!(super::said_in_a_terminal(&other).as_deref(), Some("you have no category called `yachts`"));
    }

    #[test]
    fn an_entry_with_no_note_does_not_print_a_dangling_dash() {
        let entry = entry("", vec![paid("-45000.000000000000000000")]);
        assert_eq!(describe(&entry), "Recorded -45000 PYG on 2026-09-17");
    }
}
