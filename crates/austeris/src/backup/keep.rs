//! Copies nobody has to remember: one a day, and one before an upgrade changes
//! anything, in a folder that does not grow for ever.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};
use austeris_common::{Config, db};
use chrono::{Datelike, Days, NaiveDate, Utc};

use super::{catalogue, dump, summary, take};
use crate::service::Service;

/// The daily copies kept unless `AUSTERIS_BACKUP_KEEP` says otherwise.
const DAYS: usize = 14;

/// The months whose first copy is kept beyond them: a mistake in the books is
/// often found by the next statement, not within a fortnight.
const MONTHS: usize = 12;

/// The copies taken before an upgrade that are kept.
const UPGRADES: usize = 3;

/// How long a copy taken before moving to a version stands for the state
/// before it. A container that fails to start is started again and again, and
/// each time would copy the same books.
const SAME_UPGRADE: Days = Days::new(7);

pub const ENDING: &str = ".jsonl.gz";

/// The folder copies are kept in, and how many.
#[derive(Debug, Clone)]
pub struct Keeping {
    dir: PathBuf,
    days: usize,
}

impl Keeping {
    /// What `AUSTERIS_BACKUP_DIR` and `AUSTERIS_BACKUP_KEEP` ask for, or
    /// `None` when no folder is named.
    ///
    /// # Errors
    ///
    /// When the number of copies is not one.
    pub fn from_env() -> Result<Option<Self>> {
        let Some(dir) = std::env::var_os("AUSTERIS_BACKUP_DIR").filter(|dir| !dir.is_empty()) else {
            return Ok(None);
        };
        let days = match std::env::var("AUSTERIS_BACKUP_KEEP") {
            Ok(days) if !days.trim().is_empty() => days
                .trim()
                .parse()
                .ok()
                .filter(|days| *days > 0)
                .with_context(|| format!("AUSTERIS_BACKUP_KEEP is `{days}`; it is how many daily copies to keep, 1 or more"))?,
            _ => DAYS,
        };
        Ok(Some(Self { dir: dir.into(), days }))
    }

    /// The folder.
    #[must_use]
    pub fn dir(&self) -> &std::path::Path {
        &self.dir
    }

    /// Takes today's copy unless there is one, and clears out the ones that
    /// have had their time. `false` when there is nothing to copy yet.
    ///
    /// # Errors
    ///
    /// When the copy cannot be taken or the folder cannot be read.
    pub async fn today(&self, config: &Config) -> Result<bool> {
        let path = self.dir.join(daily(Utc::now().date_naive()));
        if path.exists() {
            return Ok(true);
        }
        let mut connection = db::connection(config, "austeris-backup").await?;
        if dump::holds(&mut connection).await?.is_none() {
            return Ok(false);
        }
        drop(connection);
        let (_, rows) = take(config, &path).await?;
        tracing::info!(copy = %path.display(), "kept a copy of the books: {}", summary(&rows));
        self.clear_out()?;
        Ok(true)
    }

    /// Takes a copy when this version is about to change the database.
    ///
    /// Each schema migrates itself as austeris starts, and a migration that
    /// ran is not undone by going back to the old image. Refused rather than
    /// passed over when the copy cannot be taken: that is a full disk or a
    /// folder nobody can write to, and neither is a state to change someone's
    /// books in.
    ///
    /// # Errors
    ///
    /// When there is something to change and the copy cannot be taken.
    pub async fn before_upgrade(&self, config: &Config) -> Result<()> {
        let mut connection = db::connection(config, "austeris-backup").await?;
        let versions = catalogue::versions(&mut connection).await?;
        let changes = Service::running().iter().any(|service| {
            let (Some(schema), Some(migrator)) = (service.schema(), service.migrator()) else {
                return false;
            };
            // A schema that is not there yet is made, and nothing is changed.
            versions
                .get(schema)
                .is_some_and(|at| migrator.iter().any(|m| !m.migration_type.is_down_migration() && m.version > *at))
        });
        if !changes || dump::holds(&mut connection).await?.is_none() {
            return Ok(());
        }
        drop(connection);

        let today = Utc::now().date_naive();
        let version = env!("CARGO_PKG_VERSION");
        let taken_already = self
            .names()?
            .iter()
            .filter_map(|name| before(name))
            .any(|(day, to)| to == version && day + SAME_UPGRADE >= today);
        if taken_already {
            return Ok(());
        }

        let path = self.dir.join(format!("austeris-{today}-before-{version}{ENDING}"));
        let (_, rows) = take(config, &path).await.with_context(|| {
            format!(
                "austeris {version} changes the database, and the copy it takes first could not be kept in {}. Make the folder writable, or start without copies (AUSTERIS_BACKUP_DIR empty)",
                self.dir.display()
            )
        })?;
        tracing::info!(copy = %path.display(), "kept a copy of the books as they were before {version}: {}", summary(&rows));
        self.clear_out()
    }

    /// The day of the newest copy austeris took by itself.
    ///
    /// # Errors
    ///
    /// When the folder cannot be read.
    pub fn newest(&self) -> Result<Option<NaiveDate>> {
        Ok(self
            .names()?
            .iter()
            .filter_map(|name| day(name).or_else(|| before(name).map(|(day, _)| day)))
            .max())
    }

    fn clear_out(&self) -> Result<()> {
        for name in outlived(&self.names()?, self.days) {
            let path = self.dir.join(&name);
            std::fs::remove_file(&path).with_context(|| format!("clearing out {}", path.display()))?;
        }
        Ok(())
    }

    fn names(&self) -> Result<Vec<String>> {
        if !self.dir.exists() {
            return Ok(Vec::new());
        }
        let folder = std::fs::read_dir(&self.dir).with_context(|| format!("reading {}", self.dir.display()))?;
        Ok(folder.flatten().filter_map(|entry| entry.file_name().into_string().ok()).collect())
    }
}

/// Keeps a copy a day for as long as the process runs. Never returns.
///
/// Asked every hour rather than once a day: a machine switched off at night
/// has its copy an hour after it is back, and one that failed is tried again.
/// A new installation is asked again in seconds: in a process of its own this
/// starts beside the services, before they have made anything to copy.
pub async fn every_day(config: Config, keeping: Keeping) {
    loop {
        let wait = match keeping.today(&config).await {
            Ok(true) => Duration::from_hours(1),
            Ok(false) => Duration::from_secs(5),
            Err(error) => {
                tracing::error!(error = format!("{error:#}"), "no copy of the books was kept today; trying again in an hour");
                Duration::from_hours(1)
            }
        };
        tokio::time::sleep(wait).await;
    }
}

/// The name of a day's copy.
fn daily(day: NaiveDate) -> String {
    format!("austeris-{day}{ENDING}")
}

/// The day a name says it is the copy of, when it is one.
fn day(name: &str) -> Option<NaiveDate> {
    name.strip_prefix("austeris-")?.strip_suffix(ENDING)?.parse().ok()
}

/// The day and the version of a copy taken before an upgrade.
fn before(name: &str) -> Option<(NaiveDate, &str)> {
    let (day, version) = name.strip_prefix("austeris-")?.strip_suffix(ENDING)?.split_once("-before-")?;
    // `before-restore` is a copy somebody's command took: theirs to delete.
    version
        .starts_with(|first: char| first.is_ascii_digit())
        .then_some((day.parse().ok()?, version))
}

/// The copies that have had their time: past the newest `days`, and not the
/// first of one of the last twelve months. Only names this module gives - a
/// file somebody put here is somebody's.
fn outlived(names: &[String], days: usize) -> Vec<String> {
    let mut daily: Vec<(NaiveDate, &String)> = names.iter().filter_map(|name| Some((day(name)?, name))).collect();
    daily.sort_unstable();
    let mut months = BTreeSet::new();
    let firsts: BTreeSet<NaiveDate> = daily
        .iter()
        .map(|(day, _)| *day)
        .filter(|day| months.insert((day.year(), day.month())))
        .collect();
    let monthly: BTreeSet<NaiveDate> = firsts.into_iter().rev().take(MONTHS).collect();
    let outlived_days = daily.iter().rev().skip(days).filter(|(day, _)| !monthly.contains(day)).map(|(_, name)| *name);

    let mut upgrades: Vec<(NaiveDate, &String)> = names.iter().filter_map(|name| Some((before(name)?.0, name))).collect();
    upgrades.sort_unstable();
    let outlived_upgrades = upgrades.iter().rev().skip(UPGRADES).map(|(_, name)| *name);

    outlived_days.chain(outlived_upgrades).cloned().collect()
}

#[cfg(test)]
mod tests {
    use chrono::{Days, NaiveDate};

    use super::{before, daily, day, outlived};

    fn date(text: &str) -> NaiveDate {
        text.parse().expect("a date")
    }

    #[test]
    fn a_fortnight_is_kept_and_the_first_of_every_month_for_a_year() {
        // A copy a day for two years.
        let last = date("2028-03-10");
        let names: Vec<String> = (0..730).map(|back| daily(last - Days::new(back))).collect();
        let gone = outlived(&names, 14);
        let kept: Vec<&String> = names.iter().filter(|name| !gone.contains(name)).collect();

        assert!(kept.contains(&&daily(last)) && kept.contains(&&daily(date("2028-02-26"))));
        assert!(!kept.contains(&&daily(date("2028-02-25"))), "the fifteenth day back is kept");
        for first in ["2028-03-01", "2028-02-01", "2027-04-01"] {
            assert!(kept.contains(&&daily(date(first))), "{first} is gone");
        }
        assert!(!kept.contains(&&daily(date("2027-03-11"))), "a year ago is still kept");
        // The first of March is one of the fourteen already.
        assert_eq!(kept.len(), 14 + 11, "{kept:?}");
    }

    #[test]
    fn a_month_first_copied_on_its_twentieth_keeps_that_one() {
        let names: Vec<String> = ["2027-01-20", "2027-01-21", "2027-01-22", "2027-02-02"].map(|day| daily(date(day))).into();
        assert_eq!(outlived(&names, 1), [daily(date("2027-01-22")), daily(date("2027-01-21"))]);
    }

    #[test]
    fn what_somebody_else_put_in_the_folder_is_theirs() {
        let theirs = [
            "austeris-2020-01-01-120000.jsonl.gz",
            "austeris-2020-01-01-120000-before-restore.jsonl.gz",
            "austeris-2020-01-01.dump",
            "austeris-last-year.jsonl.gz",
            ".austeris-2020-01-01.jsonl.gz.part",
            "notes.txt",
        ]
        .map(ToOwned::to_owned);
        let mut names = theirs.to_vec();
        names.extend((1..=9).map(|n| daily(date(&format!("2027-01-0{n}")))));
        let gone = outlived(&names, 1);
        assert_eq!(gone.len(), 7, "the newest and the first of the month stay: {gone:?}");
        assert!(theirs.iter().all(|name| !gone.contains(name)), "{gone:?}");
    }

    #[test]
    fn three_upgrades_back_are_kept() {
        let names: Vec<String> = ["0.17.0", "0.18.0", "0.19.0", "0.20.0"]
            .iter()
            .zip(1..)
            .map(|(version, month)| format!("austeris-2027-0{month}-05-before-{version}.jsonl.gz"))
            .collect();
        assert_eq!(outlived(&names, 14), ["austeris-2027-01-05-before-0.17.0.jsonl.gz"]);
        assert_eq!(before(&names[3]), Some((date("2027-04-05"), "0.20.0")));
        assert_eq!(day(&names[3]), None);
    }
}
