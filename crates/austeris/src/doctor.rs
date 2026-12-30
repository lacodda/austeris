//! `austeris doctor`: what an operator would go and look at, looked at.
//!
//! It asks the installation the questions a person asks when something is off -
//! does every part answer, is the database where this version wants it, are the
//! prices coming, is there a copy, is there room - and says each answer in a
//! line. It looks and changes nothing: what to do about a line is in the line.
//!
//! Every finding is said twice, and the second time without anything of whose
//! installation it is: that is the report to attach to an issue
//! (`--report`), so nobody has to go through their own output looking for what
//! not to publish.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use austeris_common::{Config, db};
use chrono::Utc;
use sqlx::PgConnection;

use crate::backup::{Keeping, versions};
use crate::gateway::Installation;
use crate::service::Service;

/// Arguments to `austeris doctor`.
#[derive(Debug, clap::Args)]
pub struct Args {
    /// Write it as a report to attach to an issue: a file, or `-` for stdout.
    /// No name, address, amount or path of yours is in it.
    #[arg(long, value_name = "FILE")]
    pub report: Option<PathBuf>,
}

/// The oldest PostgreSQL the migrations run on.
const POSTGRES: i32 = 15;

/// How many days old the newest copy may be before it is worth saying.
const COPY_DAYS: i64 = 2;

/// Room below which the next copy, or PostgreSQL itself, may not fit.
const DISK_LOW: u64 = 1_000_000_000;

/// Memory below which a receipt's photo being read may be the last straw.
const MEMORY_LOW: u64 = 150_000_000;

/// How much a finding matters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum State {
    /// As it should be.
    Fine,
    /// Worth knowing, and somebody's choice.
    Note,
    /// Works, and will not for ever.
    Warning,
    /// Does not work.
    Broken,
}

impl State {
    fn word(self) -> &'static str {
        match self {
            Self::Fine => "ok",
            Self::Note => "note",
            Self::Warning => "warn",
            Self::Broken => "FAIL",
        }
    }
}

/// One thing looked at.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Finding {
    state: State,
    about: &'static str,
    /// As the operator is told it.
    said: String,
    /// The same with nothing of theirs in it.
    plainly: String,
}

impl Finding {
    /// A finding with nothing of anybody's in it.
    fn new(state: State, about: &'static str, said: impl Into<String>) -> Self {
        let said = said.into();
        Self {
            state,
            about,
            plainly: said.clone(),
            said,
        }
    }

    /// What a report says instead.
    fn plainly(mut self, plainly: impl Into<String>) -> Self {
        self.plainly = plainly.into();
        self
    }
}

/// Runs the subcommand.
///
/// # Errors
///
/// When something is broken - so a script can ask - or a report cannot be
/// written.
pub async fn run(args: &Args) -> Result<()> {
    let config = Config::from_env()?;
    let findings = look(&config).await;

    match &args.report {
        Some(to) => write_report(to, &report(&findings))?,
        None => print(&findings),
    }
    let broken = findings.iter().filter(|finding| finding.state == State::Broken).count();
    if broken > 0 {
        bail!("{broken} of {} are not as they should be", findings.len());
    }
    Ok(())
}

/// Looks at everything, in the order one thing rests on another.
async fn look(config: &Config) -> Vec<Finding> {
    let running = services(config).await;
    let apart = running.apart;
    let mut findings = running.findings;
    findings.extend(database(config, apart).await);
    findings.extend(copies());
    findings.extend(imports());
    findings.extend(machine());
    findings
}

/// What the services said, and how the installation runs.
struct Running {
    findings: Vec<Finding>,
    /// A container per service: this process has the settings of one of them.
    apart: bool,
}

/// Asks the gateway which services answer.
async fn services(config: &Config) -> Running {
    let port = config.bind.rsplit(':').next().unwrap_or("8080");
    // Where it was said to be; in this container; in the gateway's own.
    let told = std::env::var("AUSTERIS_URL").ok().filter(|url| !url.is_empty());
    let places = told.map_or_else(
        || vec![(format!("http://127.0.0.1:{port}"), false), ("http://gateway:8080".to_owned(), true)],
        |url| vec![(url.trim_end_matches('/').to_owned(), false)],
    );

    let client = austeris_common::http::client();
    let mut answered = false;
    for (place, apart) in &places {
        // Longer than the gateway gives each service to answer it.
        let asked = client.get(format!("{place}/api/v1/installation")).timeout(Duration::from_secs(10)).send().await;
        let Ok(response) = asked else { continue };
        if response.status().is_success()
            && let Ok(text) = response.text().await
            && let Ok(installation) = serde_json::from_str::<Installation>(&text)
        {
            return Running {
                findings: told_by(&installation),
                apart: *apart,
            };
        }
        // Something is there and does not know the question: a service on its
        // own, or an austeris from before it.
        answered = true;
    }

    let finding = if answered {
        Finding::new(
            State::Warning,
            "services",
            "austeris answers, and cannot say which services do: it is older than this one, or this is not where its gateway is",
        )
    } else {
        let tried: Vec<&str> = places.iter().map(|(place, _)| place.as_str()).collect();
        Finding::new(
            State::Broken,
            "services",
            format!(
                "nothing answers at {}. Is it started? Ask where it runs: docker compose exec austeris austeris doctor",
                tried.join(" or ")
            ),
        )
        .plainly("nothing answers where the gateway should be")
    };
    Running {
        findings: vec![finding],
        apart: false,
    }
}

/// What the gateway's answer comes to.
fn told_by(installation: &Installation) -> Vec<Finding> {
    let mut findings = Vec::new();
    if installation.version != env!("CARGO_PKG_VERSION") {
        findings.push(Finding::new(
            State::Warning,
            "version",
            format!(
                "austeris {} is running, and this is {}: start it again to have the new one",
                installation.version,
                env!("CARGO_PKG_VERSION")
            ),
        ));
    }
    let names = |ready: bool| -> Vec<&str> {
        let these = installation.services.iter().filter(|service| service.ready == ready);
        these.map(|service| service.name.as_str()).collect()
    };
    let silent = names(false);
    if silent.is_empty() {
        findings.push(Finding::new(State::Fine, "services", format!("{} answer", listed(&names(true)))));
    } else {
        findings.push(Finding::new(
            State::Broken,
            "services",
            format!("{} not ready; its log says why: docker compose logs", listed(&silent)),
        ));
    }
    let off: Vec<&str> = Service::routed()
        .iter()
        .filter(|service| service.is_switched_off())
        .map(|service| service.as_str())
        .collect();
    if !off.is_empty() {
        findings.push(Finding::new(State::Note, "modules", format!("switched off: {}", listed(&off))));
    }
    findings
}

/// The database, and what is in it.
async fn database(config: &Config, apart: bool) -> Vec<Finding> {
    if config.database_url.is_none() {
        return vec![Finding::new(
            State::Note,
            "database",
            "not looked at: AUSTERIS_DATABASE_URL is not set here. Ask in a container that has it",
        )];
    }
    let mut connection = match db::connection(config, "austeris-doctor").await {
        Ok(connection) => connection,
        Err(error) => {
            // The reason names the server, the user or the database.
            return vec![Finding::new(State::Broken, "database", format!("{error:#}")).plainly("the database cannot be reached")];
        }
    };

    let mut findings = Vec::new();
    match server(&mut connection).await {
        Ok(finding) => findings.push(finding),
        Err(error) => return vec![unreadable("database", &error)],
    }
    let at = match versions(&mut connection).await {
        Ok(at) => at,
        Err(error) => {
            findings.push(unreadable("schemas", &error));
            return findings;
        }
    };
    findings.push(schemas(&at));
    // Asked only of a schema that is there: a service makes its own, and a
    // question is not the way to make one.
    let brought_up = |service: Service| service.schema().is_some_and(|schema| at.contains_key(schema));
    if brought_up(Service::Ledger) {
        findings.extend(books(config).await.unwrap_or_else(|error| vec![unreadable("books", &error)]));
    }
    if brought_up(Service::Market) {
        findings.extend(prices(config, apart).await.unwrap_or_else(|error| vec![unreadable("prices", &error)]));
    }
    findings
}

/// A question the database refused to answer.
fn unreadable(about: &'static str, error: &anyhow::Error) -> Finding {
    Finding::new(State::Broken, about, format!("{error:#}")).plainly("the database refuses to be read")
}

/// Which PostgreSQL it is and how much is in it.
async fn server(connection: &mut PgConnection) -> Result<Finding> {
    let (number, version, size): (i32, String, i64) =
        sqlx::query_as("SELECT current_setting('server_version_num')::int, current_setting('server_version'), pg_database_size(current_database())")
            .fetch_one(connection)
            .await
            .context("asking PostgreSQL what it is")?;
    // `18.1 (Debian 18.1-1.pgdg13+2)`: the build is nobody's question.
    let version = version.split_whitespace().next().unwrap_or("?").to_owned();
    if number / 10_000 < POSTGRES {
        return Ok(Finding::new(
            State::Broken,
            "database",
            format!("PostgreSQL {version}: austeris needs {POSTGRES} or newer"),
        ));
    }
    let size = u64::try_from(size).unwrap_or_default();
    Ok(Finding::new(
        State::Fine,
        "database",
        format!("PostgreSQL {version}, {} of books", crate::backup::in_bytes(size)),
    ))
}

/// Whether every schema is where this version wants it.
fn schemas(at: &std::collections::BTreeMap<String, i64>) -> Finding {
    let mut behind = Vec::new();
    let mut ahead = Vec::new();
    let mut absent = Vec::new();
    let mut there = 0;
    for service in Service::running() {
        let (Some(schema), Some(migrator)) = (service.schema(), service.migrator()) else {
            continue;
        };
        let wanted = migrator.iter().map(|migration| migration.version).max();
        match (at.get(schema).copied(), wanted) {
            (None, _) => absent.push(schema),
            (Some(at), Some(wanted)) if at < wanted => behind.push(schema),
            (Some(at), Some(wanted)) if at > wanted => ahead.push(schema),
            _ => there += 1,
        }
    }
    if !ahead.is_empty() {
        return Finding::new(
            State::Broken,
            "schemas",
            format!(
                "{} changed by a newer austeris than this one ({}): go back to that version",
                listed(&ahead),
                env!("CARGO_PKG_VERSION")
            ),
        );
    }
    if !behind.is_empty() || !absent.is_empty() {
        behind.extend(absent);
        return Finding::new(
            State::Warning,
            "schemas",
            format!("{} not at this version yet: austeris brings each up as it starts", listed(&behind)),
        );
    }
    Finding::new(State::Fine, "schemas", format!("all {there} where this version wants them"))
}

/// Whether the books hold together, and whether there are rates to add them up.
async fn books(config: &Config) -> Result<Vec<Finding>> {
    let pool = db::connect(config, austeris_ledger::SCHEMA).await?;
    let mut findings = Vec::new();

    let unbalanced = austeris_ledger::repository::unbalanced(&pool).await?;
    findings.push(match unbalanced.as_slice() {
        [] => Finding::new(State::Fine, "books", "every entry balances"),
        [first, ..] => Finding::new(
            State::Broken,
            "books",
            format!("{first}. The database does not take such an entry: it was changed by something that put its rules aside"),
        )
        .plainly(format!("{} or more entries do not balance", unbalanced.len())),
    });

    let behind = austeris_ledger::repository::rates_behind(&pool, Utc::now().date_naive()).await?;
    findings.push(if behind.is_empty() {
        Finding::new(State::Fine, "rates", "current for every currency kept beside another")
    } else {
        let said: Vec<String> = behind
            .iter()
            .map(|rate| {
                rate.newest.map_or_else(
                    || format!("{} has never had one", rate.currency),
                    |day| format!("the newest for {} is of {day}", rate.currency),
                )
            })
            .collect();
        Finding::new(
            State::Warning,
            "rates",
            format!("{}: totals across currencies use what there is, and say so", said.join(", ")),
        )
        // Which currencies somebody keeps money in is theirs to say.
        .plainly(format!("{} currencies without a current rate", behind.len()))
    });
    pool.close().await;
    Ok(findings)
}

/// Whether each source still says anything.
async fn prices(config: &Config, apart: bool) -> Result<Vec<Finding>> {
    let pool = db::connect(config, austeris_market::SCHEMA).await?;
    let sources = austeris_market::refresh::Sources::from_env().status(&pool).await?;
    pool.close().await;
    Ok(sources
        .iter()
        .map(|source| {
            let name = &source.name;
            let newest = source.last_observed_at.map(|at| at.format("%Y-%m-%d %H:%M UTC").to_string());
            match (&source.off_because, newest) {
                // Its key may well be set, in the container that has it.
                (Some(why), None) if apart => Finding::new(State::Note, "prices", format!("{name}: nothing yet, and here {why}")),
                (Some(why), _) if !apart => Finding::new(State::Note, "prices", format!("{name}: off, {why}")),
                (_, None) => Finding::new(
                    State::Warning,
                    "prices",
                    format!("{name}: nothing from it yet; it is asked every hour, and the log says what it answers"),
                ),
                (_, Some(newest)) if source.stale => Finding::new(
                    State::Warning,
                    "prices",
                    format!("{name}: nothing since {newest}; it is asked every hour, and the log says what it answers"),
                ),
                (_, Some(newest)) => Finding::new(State::Fine, "prices", format!("{name}: the newest is of {newest}")),
            }
        })
        .collect())
}

/// Whether the books are copied, and when they last were.
fn copies() -> Vec<Finding> {
    let keeping = match Keeping::from_env() {
        Ok(Some(keeping)) => keeping,
        Ok(None) => {
            return vec![Finding::new(
                State::Warning,
                "copies",
                "none are kept: AUSTERIS_BACKUP_DIR names no folder. Take one: austeris backup",
            )];
        }
        Err(error) => return vec![Finding::new(State::Broken, "copies", format!("{error:#}"))],
    };
    let folder = keeping.dir().display();
    let today = Utc::now().date_naive();
    vec![match keeping.newest() {
        Err(error) => Finding::new(State::Broken, "copies", format!("{error:#}")).plainly("the folder of the copies cannot be read"),
        Ok(None) => Finding::new(State::Warning, "copies", format!("none in {folder} yet; the first is taken as austeris starts"))
            .plainly("none yet; the first is taken as austeris starts"),
        Ok(Some(day)) if (today - day).num_days() > COPY_DAYS => Finding::new(
            State::Warning,
            "copies",
            format!("the newest in {folder} is of {day}; the log says why there is none since"),
        )
        .plainly(format!("the newest is {} days old", (today - day).num_days())),
        Ok(Some(day)) => Finding::new(State::Fine, "copies", format!("the newest is of {day}, in {folder}")).plainly(format!("the newest is of {day}")),
    }]
}

/// What the imports module needs from the machine.
fn imports() -> Vec<Finding> {
    if Service::Imports.is_switched_off() {
        return Vec::new();
    }
    let mut findings = vec![austeris_imports::slip::Ocr::find().map_or_else(
        || Finding::new(State::Note, "slips", "not read from photos: Tesseract is not on this machine"),
        |ocr| Finding::new(State::Fine, "slips", format!("read from photos by Tesseract: {}", ocr.languages())),
    )];
    if let Some(inbox) = std::env::var_os("AUSTERIS_INBOX").filter(|inbox| !inbox.is_empty()) {
        let inbox = PathBuf::from(inbox);
        findings.push(match std::fs::read_dir(&inbox) {
            Ok(_) => Finding::new(State::Fine, "inbox", format!("receipts are taken in from {}", inbox.display())).plainly("a folder is watched"),
            Err(error) => Finding::new(State::Warning, "inbox", format!("{} cannot be read: {error}", inbox.display()))
                .plainly(format!("the watched folder cannot be read: {}", error.kind())),
        });
    }
    findings
}

/// How much room is left, where the copies go, and how much memory.
fn machine() -> Vec<Finding> {
    let mut findings = Vec::new();
    let folder = Keeping::from_env()
        .ok()
        .flatten()
        .map(|keeping| keeping.dir().to_owned())
        .filter(|folder| folder.exists())
        .unwrap_or_else(|| PathBuf::from("."));
    findings.push(match fs4::available_space(&folder) {
        Ok(free) => {
            let said = format!("{} free", crate::backup::in_bytes(free));
            if free < DISK_LOW {
                Finding::new(State::Warning, "disk", format!("{said}: a copy, or PostgreSQL itself, may soon not fit"))
            } else {
                Finding::new(State::Fine, "disk", said)
            }
        }
        Err(error) => Finding::new(State::Note, "disk", format!("how much is free is not known: {}", error.kind())),
    });
    // Linux says it in a file; elsewhere there is nothing to ask without a
    // library for it, and austeris is not run for long elsewhere.
    if let Some(available) = std::fs::read_to_string("/proc/meminfo").ok().as_deref().and_then(available_memory) {
        let said = format!("{} available", crate::backup::in_bytes(available));
        findings.push(if available < MEMORY_LOW {
            Finding::new(State::Warning, "memory", format!("{said}: reading a photo, or a second service, may not fit"))
        } else {
            Finding::new(State::Fine, "memory", said)
        });
    }
    findings
}

/// `MemAvailable` of `/proc/meminfo`, in bytes.
fn available_memory(meminfo: &str) -> Option<u64> {
    let line = meminfo.lines().find_map(|line| line.strip_prefix("MemAvailable:"))?;
    let kibibytes: u64 = line.trim().strip_suffix("kB")?.trim().parse().ok()?;
    Some(kibibytes * 1024)
}

/// `identity, ledger and market`.
fn listed(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [only] => (*only).to_owned(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

fn print(findings: &[Finding]) {
    println!("austeris {}", env!("CARGO_PKG_VERSION"));
    println!();
    for finding in findings {
        println!("  {:<4}  {:<8}  {}", finding.state.word(), finding.about, finding.said);
    }
    println!();
    let worst = findings.iter().map(|finding| finding.state).max().unwrap_or(State::Fine);
    if worst < State::Warning {
        println!("Nothing to do.");
    }
}

/// Settings whose value says something about the installation and nothing about
/// anybody. The others are said to be set, and no more.
const PLAIN_SETTINGS: &[&str] = &[
    "AUSTERIS_ACQUIRE_TIMEOUT_SECS",
    "AUSTERIS_BACKUP_KEEP",
    "AUSTERIS_DEMO",
    "AUSTERIS_IMPORTS",
    "AUSTERIS_MAX_CONNECTIONS",
    "AUSTERIS_PORTFOLIO",
    "AUSTERIS_SECURE_COOKIES",
];

/// The findings as Markdown, to be pasted into an issue as they are.
fn report(findings: &[Finding]) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "### austeris doctor\n");
    let _ = writeln!(
        out,
        "austeris {} on {} {}\n",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    let _ = writeln!(out, "| | | |\n| --- | --- | --- |");
    for finding in findings {
        let _ = writeln!(
            out,
            "| {} | {} | {} |",
            finding.state.word(),
            finding.about,
            finding.plainly.replace('|', "\\|")
        );
    }

    let mut settings: Vec<(String, String)> = std::env::vars_os()
        .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().unwrap_or_default())))
        .filter(|(name, value)| name.starts_with("AUSTERIS_") && !value.is_empty())
        .collect();
    settings.sort_unstable();
    let _ = writeln!(out, "\nSettings:\n");
    for (name, value) in settings {
        let said = if PLAIN_SETTINGS.contains(&name.as_str()) {
            format!("`{value}`")
        } else {
            "set".to_owned()
        };
        let _ = writeln!(out, "- `{name}`: {said}");
    }
    out
}

fn write_report(to: &Path, report: &str) -> Result<()> {
    if to == Path::new("-") {
        print!("{report}");
        return Ok(());
    }
    std::fs::write(to, report).with_context(|| format!("writing {}", to.display()))?;
    println!("Written to {}: what was found and which settings are set.", to.display());
    println!("No name, address, amount or path of yours is in it. Attach it to an issue:");
    println!("  https://github.com/lacodda/austeris/issues/new");
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::{Finding, State, available_memory, listed, report, schemas, told_by};
    use crate::gateway::{Installation, ServiceReady};
    use crate::service::Service;

    fn installation(version: &str, silent: &[&str]) -> Installation {
        Installation {
            version: version.to_owned(),
            services: ["identity", "ledger", "market"]
                .iter()
                .map(|name| ServiceReady {
                    name: (*name).to_owned(),
                    ready: !silent.contains(name),
                })
                .collect(),
        }
    }

    #[test]
    fn a_service_that_does_not_answer_is_named() {
        let this = env!("CARGO_PKG_VERSION");
        assert_eq!(
            told_by(&installation(this, &[])),
            [Finding::new(State::Fine, "services", "identity, ledger and market answer")]
        );
        let findings = told_by(&installation(this, &["ledger"]));
        assert_eq!(findings[0].state, State::Broken);
        assert!(findings[0].said.starts_with("ledger not ready"), "{findings:?}");

        // The image was pulled and the container is still the old one.
        assert_eq!(told_by(&installation("0.1.0", &[]))[0].about, "version");
    }

    #[test]
    fn a_schema_is_behind_ahead_or_where_it_should_be() {
        let newest = |service: &Service| service.migrator().and_then(|migrator| migrator.iter().map(|m| m.version).max());
        let here: BTreeMap<String, i64> = Service::running()
            .iter()
            .filter_map(|service| Some((service.schema()?.to_owned(), newest(service)?)))
            .collect();
        assert_eq!(schemas(&here).state, State::Fine);

        let mut behind = here.clone();
        behind.insert("ledger".to_owned(), 1);
        assert_eq!(schemas(&behind).state, State::Warning);
        assert!(schemas(&behind).said.starts_with("ledger not at this version"), "{}", schemas(&behind).said);

        let mut ahead = here.clone();
        ahead.insert("ledger".to_owned(), i64::MAX);
        assert_eq!(schemas(&ahead).state, State::Broken);

        let mut without = here;
        without.remove("dashboard");
        assert_eq!(schemas(&without).state, State::Warning);
    }

    #[test]
    fn a_report_says_what_was_found_without_saying_whose() {
        let findings = [
            Finding::new(State::Broken, "database", "connecting to postgres://ivan@nas.home").plainly("the database cannot be reached"),
            Finding::new(State::Fine, "disk", "12.3 GB free"),
        ];
        let report = report(&findings);
        assert!(report.contains("| FAIL | database | the database cannot be reached |"), "{report}");
        assert!(report.contains("| ok | disk | 12.3 GB free |"), "{report}");
        assert!(!report.contains("ivan"), "{report}");
    }

    #[test]
    fn memory_is_read_from_what_linux_says() {
        let meminfo = "MemTotal:        3884344 kB\nMemFree:          118580 kB\nMemAvailable:    2451280 kB\n";
        assert_eq!(available_memory(meminfo), Some(2_451_280 * 1024));
        assert_eq!(available_memory("MemTotal: 1 kB\n"), None);
    }

    #[test]
    fn a_list_reads_as_a_person_says_it() {
        assert_eq!(listed(&["ledger"]), "ledger");
        assert_eq!(listed(&["ledger", "market"]), "ledger and market");
        assert_eq!(listed(&["identity", "ledger", "market"]), "identity, ledger and market");
    }
}
