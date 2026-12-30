//! `austeris backup` and `austeris restore` as somebody runs them: the binary,
//! on databases of their own, with a household in them.
//!
//! Without `AUSTERIS_DATABASE_URL` these skip themselves, like every database
//! test, and the CI job that owns them fails when they do.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::Value;
use sqlx::{AssertSqlSafe, PgPool};

/// The marker the CI job greps for; changing it means changing that job too.
const SKIP: &str = "skipped: AUSTERIS_DATABASE_URL is not set";

/// A database of a test's own, dropped and made again on every run, and a
/// folder beside it.
struct Installation {
    url: String,
    pool: PgPool,
    folder: PathBuf,
}

impl Installation {
    async fn new(server: &str, name: &str) -> Self {
        let admin = PgPool::connect(server).await.expect("connecting to the test server");
        let database = format!("austeris_test_backup_{name}");
        for statement in [
            format!("DROP DATABASE IF EXISTS {database} WITH (FORCE)"),
            format!("CREATE DATABASE {database}"),
        ] {
            sqlx::query(AssertSqlSafe(statement)).execute(&admin).await.expect("making this run's database");
        }
        admin.close().await;

        let (server, _) = server.rsplit_once('/').expect("a database URL names its database");
        let url = format!("{server}/{database}");
        let folder = std::env::temp_dir().join(format!("austeris-backup-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).expect("a folder for the copies");
        Self {
            pool: PgPool::connect(&url).await.expect("connecting to it"),
            url,
            folder,
        }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_austeris"));
        command
            .args(args)
            .current_dir(&self.folder)
            .env("AUSTERIS_DATABASE_URL", &self.url)
            .env("RUST_LOG", "warn")
            .env_remove("AUSTERIS_BACKUP_DIR")
            .env_remove("AUSTERIS_BACKUP_KEEP")
            .env_remove("AUSTERIS_DEMO");
        command
    }

    /// Runs a command that has to work, and hands back what it said.
    fn run(&self, args: &[&str]) -> String {
        let output = self.command(args).output().expect("running austeris");
        assert!(output.status.success(), "austeris {}: {}", args.join(" "), said(&output));
        said(&output)
    }

    /// Runs a command that has to be refused, and hands back why.
    fn refused(&self, args: &[&str]) -> String {
        let output = self.command(args).output().expect("running austeris");
        assert!(!output.status.success(), "austeris {} went through: {}", args.join(" "), said(&output));
        said(&output)
    }

    /// Takes a copy into this installation's folder.
    fn copy(&self, name: &str) -> PathBuf {
        let path = self.folder.join(name);
        self.run(&["backup", path.to_str().expect("a path")]);
        path
    }

    async fn count(&self, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql).fetch_one(&self.pool).await.expect(sql)
    }

    /// Takes the ledger back to what it was before accounts had an order. What
    /// that schema has no place for goes first: undoing refuses to lose it.
    async fn ledger_before_accounts_had_an_order(&self) {
        sqlx::query("DELETE FROM ledger.reconciliations")
            .execute(&self.pool)
            .await
            .expect("forgetting the reconciliations");
        self.run(&["migrate", "--service", "ledger", "--undo-to", "20261120100003"]);
    }

    /// Every schema in the database, by name.
    async fn schemas(&self) -> Vec<String> {
        sqlx::query_scalar("SELECT nspname::text FROM pg_namespace WHERE nspname !~ '^(pg_|information_schema|public)' ORDER BY 1")
            .fetch_all(&self.pool)
            .await
            .expect("the schemas")
    }
}

impl Drop for Installation {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

fn said(output: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr))
}

fn unpacked(copy: &Path) -> String {
    let mut text = String::new();
    flate2::read::GzDecoder::new(std::fs::File::open(copy).expect("the copy"))
        .read_to_string(&mut text)
        .expect("gzip");
    text
}

/// What a copy carries, apart from when it was taken and by whom.
fn rows(copy: &Path) -> Vec<String> {
    let text = unpacked(copy);
    let mut lines: Vec<String> = text.lines().skip(1).map(ToOwned::to_owned).collect();
    // The last line's hash covers the first line, which has the time in it.
    lines.pop();
    lines
}

fn server() -> Option<String> {
    let server = std::env::var("AUSTERIS_DATABASE_URL").ok();
    if server.is_none() {
        eprintln!("{SKIP}");
    }
    server
}

const SCHEMAS: [&str; 6] = ["dashboard", "identity", "imports", "ledger", "market", "portfolio"];

#[tokio::test]
async fn books_put_back_are_the_books_that_were_copied() {
    let Some(server) = server() else { return };
    let home = Installation::new(&server, "home").await;
    home.run(&["migrate"]);
    home.run(&["demo"]);
    let copy = home.copy("home.jsonl.gz");

    // Nobody's session leaves the installation, and nothing else stays.
    let text = unpacked(&copy);
    assert!(!text.contains("\"identity.sessions\""), "sessions are in the copy");
    let last: Value = serde_json::from_str(text.lines().last().expect("a last line")).expect("JSON");
    let carried = last["end"]["rows"].as_object().expect("the tables");
    let there: Vec<String> = sqlx::query_scalar(
        "SELECT schemaname || '.' || tablename FROM pg_tables
          WHERE schemaname = ANY($1) AND tablename <> '_sqlx_migrations' ORDER BY 1",
    )
    .bind(SCHEMAS.map(ToOwned::to_owned).to_vec())
    .fetch_all(&home.pool)
    .await
    .expect("the tables");
    let left_out: Vec<&String> = there.iter().filter(|table| !carried.contains_key(*table)).collect();
    assert_eq!(left_out, ["identity.login_failures", "identity.sessions"]);

    let elsewhere = Installation::new(&server, "elsewhere").await;
    let restored = elsewhere.run(&["restore", copy.to_str().expect("a path")]);
    assert!(restored.contains("Restored 1 person"), "{restored}");
    assert_eq!(elsewhere.schemas().await, SCHEMAS);

    // Line for line, the history and the files with the entries among them.
    let again = elsewhere.copy("again.jsonl.gz");
    let (before, after) = (rows(&copy), rows(&again));
    assert!(
        before.iter().any(|line| line.starts_with("{\"table\":\"ledger.attachments\"")),
        "the household keeps no file"
    );
    assert_eq!(before.len(), after.len());
    if let Some((was, is)) = before.iter().zip(&after).find(|(was, is)| was != is) {
        panic!("a row came back as another:\n  {was}\n  {is}");
    }

    // The books go on from there: what the database guards is on guard, and
    // an id handed out next is a new one.
    let first = "UPDATE ledger.entry_lines SET amount = amount + 1 WHERE id = (SELECT min(id::text)::uuid FROM ledger.entry_lines)";
    let refused = sqlx::raw_sql(AssertSqlSafe(format!("SET search_path = ledger; {first}")))
        .execute(&elsewhere.pool)
        .await
        .expect_err("an entry that does not balance");
    assert!(refused.to_string().contains("does not balance"), "{refused}");
    elsewhere.run(&["demo"]);
    let remembered = "SELECT count(*) FROM ledger.entry_revisions";
    sqlx::raw_sql(
        "SET search_path = ledger; UPDATE ledger.entries SET description = description || '!' WHERE id = (SELECT min(id::text)::uuid FROM ledger.entries)",
    )
    .execute(&elsewhere.pool)
    .await
    .expect("a repair by hand");
    assert_eq!(elsewhere.count(remembered).await, home.count(remembered).await + 1);
}

#[tokio::test]
async fn an_old_copy_goes_through_the_migrations_written_since() {
    let Some(server) = server() else { return };
    let old = Installation::new(&server, "old").await;
    old.run(&["migrate"]);
    old.run(&["demo"]);
    // As the ledger was before accounts had an order, and before there was a
    // dashboard at all.
    old.ledger_before_accounts_had_an_order().await;
    sqlx::raw_sql("DROP SCHEMA dashboard CASCADE")
        .execute(&old.pool)
        .await
        .expect("no dashboard yet");
    let copy = old.copy("old.jsonl.gz");
    let first: Value = serde_json::from_str(unpacked(&copy).lines().next().expect("a first line")).expect("JSON");
    assert_eq!(first["schemas"]["ledger"], 20_261_120_100_003_i64);
    assert!(first["schemas"].get("dashboard").is_none(), "{first}");

    let new = Installation::new(&server, "new").await;
    new.run(&["restore", copy.to_str().expect("a path")]);
    assert_eq!(
        new.schemas().await,
        SCHEMAS.iter().filter(|name| **name != "dashboard").copied().collect::<Vec<_>>()
    );
    // What a migration works out from the rows was worked out from these.
    assert_eq!(new.count("SELECT count(DISTINCT position) FROM ledger.accounts").await, 7);
    let pending = new.run(&["migrate", "--dry-run", "--service", "ledger"]);
    assert!(pending.contains("up to date"), "{pending}");
}

#[tokio::test]
async fn what_is_there_is_not_lost_to_a_copy() {
    let Some(server) = server() else { return };
    let home = Installation::new(&server, "kept").await;
    home.run(&["migrate"]);
    home.run(&["demo"]);
    let copy = home.copy("kept.jsonl.gz");
    let entries = "SELECT count(*) FROM ledger.entries";
    let all = home.count(entries).await;

    // The books went on after the copy was taken.
    sqlx::raw_sql("SET search_path = ledger; DELETE FROM ledger.entries WHERE id = (SELECT min(id::text)::uuid FROM ledger.entries)")
        .execute(&home.pool)
        .await
        .expect("an entry less");
    let path = copy.to_str().expect("a path");
    let refused = home.refused(&["restore", path]);
    assert!(
        refused.contains("already holds an installation (1 person") || refused.contains("already holds an installation (1 people"),
        "{refused}"
    );
    assert!(refused.contains("--replace"), "{refused}");

    // A copy that is not whole changes nothing, however late that comes out.
    let text = unpacked(&copy);
    let short = home.folder.join("short.jsonl");
    let lines: Vec<&str> = text.lines().collect();
    std::fs::write(&short, lines[..lines.len() - 1].join("\n") + "\n").expect("a copy without its end");
    let refused = home.refused(&["restore", "--replace", short.to_str().expect("a path")]);
    assert!(refused.contains("cut short"), "{refused}");
    assert_eq!(home.count(entries).await, all - 1);
    assert_eq!(home.schemas().await, SCHEMAS, "the unfinished schemas are still there");

    // A copy from an austeris that does not exist yet.
    let newer = home.folder.join("newer.jsonl");
    let first = lines[0].replace("\"schemas\":{", "\"schemas\":{\"budgets\":20300101000001,");
    std::fs::write(&newer, format!("{first}\n{}\n", lines[1..].join("\n"))).expect("a copy of tomorrow");
    let refused = home.refused(&["restore", "--replace", newer.to_str().expect("a path")]);
    assert!(refused.contains("a newer one"), "{refused}");

    // While austeris is at work on them, the books are not swapped under it.
    let serving = sqlx::postgres::PgPoolOptions::new()
        .connect_with(
            home.url
                .parse::<sqlx::postgres::PgConnectOptions>()
                .expect("the URL")
                .application_name("austeris"),
        )
        .await
        .expect("a service at work");
    let refused = home.refused(&["restore", "--replace", path]);
    assert!(refused.contains("stop it first"), "{refused}");
    serving.close().await;

    let restored = home.run(&["restore", "--replace", path]);
    assert!(restored.contains("Copied aside what was there"), "{restored}");
    assert_eq!(home.count(entries).await, all);

    // And the way back from the way back.
    let aside = std::fs::read_dir(&home.folder)
        .expect("the folder")
        .flatten()
        .map(|entry| entry.path())
        .find(|path| path.to_string_lossy().contains("-before-restore"))
        .expect("what was there, copied aside");
    home.run(&["restore", "--replace", aside.to_str().expect("a path")]);
    assert_eq!(home.count(entries).await, all - 1);
}

#[tokio::test]
async fn a_copy_goes_through_a_pipe_both_ways() {
    let Some(server) = server() else { return };
    let home = Installation::new(&server, "piped").await;
    let nothing = home.refused(&["backup"]);
    assert!(nothing.contains("no austeris in this database"), "{nothing}");
    home.run(&["migrate"]);
    home.run(&["demo"]);

    let out = home.command(&["backup", "-"]).output().expect("a copy on stdout");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(String::from_utf8_lossy(&out.stderr).contains("Copied 1 person"));

    let elsewhere = Installation::new(&server, "piped_into").await;
    let mut restoring = elsewhere
        .command(&["restore", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("starting a restore");
    restoring.stdin.take().expect("its stdin").write_all(&out.stdout).expect("the copy");
    let restored = restoring.wait_with_output().expect("a restore");
    assert!(restored.status.success(), "{}", said(&restored));

    // Whether it is whole is asked without any database at all.
    let file = elsewhere.folder.join("piped.jsonl.gz");
    std::fs::write(&file, &out.stdout).expect("the copy as a file");
    let checked = elsewhere
        .command(&["restore", "--check", file.to_str().expect("a path")])
        .env_remove("AUSTERIS_DATABASE_URL")
        .output()
        .expect("a check");
    assert!(
        checked.status.success() && said(&checked).contains("The copy is whole: 1 person"),
        "{}",
        said(&checked)
    );
}

/// `austeris serve` on an installation, stopped when this goes.
struct Serving(std::process::Child);

impl Drop for Serving {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[tokio::test]
async fn an_upgrade_begins_with_a_copy_or_does_not_begin() {
    let Some(server) = server() else { return };
    let home = Installation::new(&server, "upgraded").await;
    home.run(&["migrate"]);
    home.run(&["demo"]);
    // The database of an austeris before accounts had an order.
    home.ledger_before_accounts_had_an_order().await;
    let version = "SELECT max(version) FROM ledger._sqlx_migrations";

    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .expect("a free port")
        .port();
    let serve = |copies: &Path| {
        let mut command = home.command(&["serve"]);
        command
            .env("AUSTERIS_BIND", format!("127.0.0.1:{port}"))
            .env("AUSTERIS_BACKUP_DIR", copies)
            .env_remove("AUSTERIS_INBOX")
            .env_remove("AUSTERIS_CMC_API_KEY");
        command
    };

    // A folder that cannot be one: a file is in its place.
    let blocked = home.folder.join("blocked");
    std::fs::write(&blocked, "a file").expect("a file");
    let refused = serve(&blocked.join("copies")).output().expect("running austeris serve");
    assert!(!refused.status.success(), "{}", said(&refused));
    assert!(said(&refused).contains("changes the database"), "{}", said(&refused));
    assert_eq!(home.count(version).await, 20_261_120_100_003, "it changed the database without a copy");

    let copies = home.folder.join("copies");
    let serving = Serving(serve(&copies).stdout(Stdio::null()).spawn().expect("starting austeris serve"));
    let client = austeris_common::http::client();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    let kept = || {
        let mut names: Vec<String> = std::fs::read_dir(&copies)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|name| !name.starts_with('.'))
            .collect();
        names.sort_unstable();
        names
    };
    // Ready, and the day's copy is there beside the one before the upgrade.
    while client.get(format!("http://127.0.0.1:{port}/readyz")).send().await.is_err() || kept().len() < 2 {
        assert!(
            std::time::Instant::now() < deadline,
            "austeris serve never came up with its copies: {:?}",
            kept()
        );
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    drop(serving);
    assert!(home.count(version).await > 20_261_120_100_003, "it did not bring the ledger up");

    let names = kept();
    let before = names
        .iter()
        .find(|name| name.contains(concat!("-before-", env!("CARGO_PKG_VERSION"))))
        .unwrap_or_else(|| panic!("no copy of the books as they were: {names:?}"));
    let first: Value = serde_json::from_str(unpacked(&copies.join(before)).lines().next().expect("a first line")).expect("JSON");
    assert_eq!(first["schemas"]["ledger"], 20_261_120_100_003_i64);

    // Started again, it neither copies the same day twice nor clears it out.
    let again = Serving(serve(&copies).stdout(Stdio::null()).spawn().expect("starting austeris serve"));
    while client.get(format!("http://127.0.0.1:{port}/readyz")).send().await.is_err() {
        assert!(std::time::Instant::now() < deadline, "austeris serve never came back");
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    drop(again);
    assert_eq!(kept(), names);
}

#[tokio::test]
async fn a_new_installation_is_copied_once_there_is_something_to_copy() {
    let Some(server) = server() else { return };
    let home = Installation::new(&server, "daily").await;
    let copies = home.folder.join("copies");

    // As compose starts it: beside the services, on a database that has
    // nothing in it yet, and nobody to restart it when that is an error.
    let mut keeping = home
        .command(&["backup", "--daily"])
        .env("AUSTERIS_BACKUP_DIR", &copies)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("running austeris");
    // Only what has its name: one being written is called something else.
    let copy = copies.join(format!("austeris-{}.jsonl.gz", chrono::Utc::now().date_naive()));
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    let early = copy.exists();
    home.run(&["migrate"]);
    home.run(&["demo"]);
    let mut waited = 0;
    while !copy.exists() && waited < 20 {
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        waited += 1;
    }
    keeping.kill().expect("stopping it");
    let output = keeping.wait_with_output().expect("what it said");

    assert!(!early, "a copy of nothing was kept");
    assert!(copy.exists(), "no copy in {waited} seconds: {}", said(&output));
    assert_eq!(said(&output), "", "it complained of a new installation");
    home.run(&["restore", "--check", copy.to_str().expect("a path")]);
}
