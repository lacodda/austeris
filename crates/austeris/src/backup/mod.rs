//! `austeris backup` and `austeris restore`: the whole installation as one
//! file, and back (ADR 0022).
//!
//! Losing a year of books costs more than anything else austeris can do wrong,
//! so taking a copy is something the installation does by itself, and putting
//! one back is one command - with the binary that is already there, and no
//! PostgreSQL client of the right version to find first.

mod catalogue;
mod dump;
mod file;
mod keep;
mod load;

use std::fs::File;
use std::io::{BufWriter, IsTerminal, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use austeris_common::{Config, db};
use chrono::Utc;

pub use catalogue::versions;
use file::{Counts, Header, Reader};
pub use keep::{Keeping, every_day};

/// Arguments to `austeris backup`.
#[derive(Debug, clap::Args)]
pub struct BackupArgs {
    /// Where to: a file, a folder, or `-` for stdout. The folder
    /// `AUSTERIS_BACKUP_DIR` names when omitted, or else the current one.
    pub to: Option<PathBuf>,

    /// Keep running, and keep a copy a day in the folder `AUSTERIS_BACKUP_DIR`
    /// names: what `austeris serve` does by itself, for an installation with a
    /// container per service.
    #[arg(long, conflicts_with = "to")]
    pub daily: bool,
}

/// Arguments to `austeris restore`.
#[derive(Debug, clap::Args)]
pub struct RestoreArgs {
    /// The copy: a file, or `-` for stdin.
    pub from: PathBuf,

    /// Put it in place of the installation that is there, which is copied
    /// aside first.
    #[arg(long, conflicts_with = "check")]
    pub replace: bool,

    /// Say whether the copy is whole and what is in it, and touch nothing.
    #[arg(long)]
    pub check: bool,
}

/// Takes a copy, or keeps one a day.
///
/// # Errors
///
/// When the database cannot be read or the copy cannot be written.
pub async fn backup(args: &BackupArgs) -> Result<()> {
    let config = Config::from_env()?;
    let keeping = Keeping::from_env()?;
    if args.daily {
        let keeping = keeping.context("--daily keeps copies in the folder AUSTERIS_BACKUP_DIR names, and it names none")?;
        tracing::info!(folder = %keeping.dir().display(), "keeping a copy of the books every day");
        every_day(config, keeping).await;
        return Ok(());
    }

    if args.to.as_deref() == Some(Path::new("-")) {
        let stdout = std::io::stdout();
        if stdout.is_terminal() {
            bail!(
                "the copy would land on the screen; send it to a file: austeris backup - > austeris{}",
                keep::ENDING
            );
        }
        let mut connection = db::connection(&config, "austeris-backup").await?;
        let (mut out, _, rows) = dump::write(&mut connection, BufWriter::new(stdout), Utc::now()).await?;
        out.flush().context("writing the copy")?;
        eprintln!("Copied {}.", summary(&rows));
        return Ok(());
    }

    let to = args.to.clone().or_else(|| keeping.map(|keeping| keeping.dir().to_owned())).unwrap_or_default();
    let path = if to.as_os_str().is_empty() || to.is_dir() { to.join(name("")) } else { to };
    let (_, rows) = take(&config, &path).await?;
    let size = std::fs::metadata(&path).with_context(|| format!("reading {}", path.display()))?.len();
    println!("Copied {}.", summary(&rows));
    println!("  {} ({}), read back and whole", path.display(), in_bytes(size));
    println!("  Everything you keep in austeris is in it, unencrypted: keep it where you would keep the books.");
    Ok(())
}

/// Puts a copy back, or says whether it could be.
///
/// # Errors
///
/// When the copy is not whole, the database already holds an installation and
/// nobody said to replace it, or austeris is running on it.
pub async fn restore(args: &RestoreArgs) -> Result<()> {
    let copy = if args.from == Path::new("-") {
        Reader::open(std::io::stdin())?
    } else {
        Reader::open(File::open(&args.from).with_context(|| format!("opening {}", args.from.display()))?)?
    };

    if args.check {
        let (header, rows) = copy.check()?;
        println!("The copy is whole: {}.", summary(&rows));
        println!("  taken {} by austeris {}", header.taken_at.format("%Y-%m-%d %H:%M UTC"), header.austeris);
        load::can_read(&header)?;
        return Ok(());
    }

    load::can_read(copy.header())?;
    let config = Config::from_env()?;
    let mut connection = db::connection(&config, "austeris-restore").await?;
    load::nobody_else_is_here(&mut connection).await?;
    let there = dump::holds(&mut connection).await?;
    drop(connection);

    if let Some(there) = there {
        if !args.replace {
            bail!(
                "this database already holds an installation ({there}). Restore into an empty one, or add --replace: what is there is copied aside first, and then this copy takes its place"
            );
        }
        // Two ways back rather than one: the wrong file is picked as easily as
        // the right one, and by the time anybody notices the old books are gone.
        let folder = Keeping::from_env()?.map(|keeping| keeping.dir().to_owned()).unwrap_or_default();
        let aside = folder.join(name("-before-restore"));
        take(&config, &aside)
            .await
            .context("the installation that is there could not be copied aside, so it was left alone")?;
        println!("Copied aside what was there: {}", aside.display());
    }

    let (header, rows) = load::read(&config, copy).await?;
    println!("Restored {}.", summary(&rows));
    println!(
        "  as it was {} in austeris {}, now at {}",
        header.taken_at.format("%Y-%m-%d %H:%M UTC"),
        header.austeris,
        env!("CARGO_PKG_VERSION")
    );
    println!("  Start austeris, and sign in: nobody's session is in a copy.");
    Ok(())
}

/// Writes a copy to a file and reads it back.
///
/// Under another name until it is whole, so a file called a copy is one.
async fn take(config: &Config, path: &Path) -> Result<(Header, Counts)> {
    if path.exists() {
        bail!("{} is there already", path.display());
    }
    let folder = path.parent().filter(|folder| !folder.as_os_str().is_empty());
    if let Some(folder) = folder {
        std::fs::create_dir_all(folder).with_context(|| format!("making {}", folder.display()))?;
    }
    let called = path.file_name().context("that is not the name of a file")?.to_string_lossy();
    let part = path.with_file_name(format!(".{called}.part"));

    let taken = write_and_read_back(config, &part).await;
    match taken {
        Ok(taken) => {
            std::fs::rename(&part, path).with_context(|| format!("naming the copy {}", path.display()))?;
            Ok(taken)
        }
        Err(error) => {
            let _ = std::fs::remove_file(&part);
            Err(error)
        }
    }
}

async fn write_and_read_back(config: &Config, part: &Path) -> Result<(Header, Counts)> {
    let file = private(part).with_context(|| format!("writing {}", part.display()))?;
    let mut connection = db::connection(config, "austeris-backup").await?;
    let (out, header, rows) = dump::write(&mut connection, BufWriter::new(file), Utc::now()).await?;
    let file = out.into_inner().map_err(std::io::IntoInnerError::into_error).context("writing the copy")?;
    // On the disk, not on its way there: the next thing to happen may be an
    // upgrade that counts on it.
    file.sync_all().context("writing the copy")?;

    let (_, read) = Reader::open(File::open(part).context("reading the copy back")?)?
        .check()
        .context("the copy does not read back as it was written")?;
    if read != rows {
        bail!("the copy does not read back as it was written: the disk it is on is not to be trusted");
    }
    Ok((header, rows))
}

/// A file nobody but its owner and the folder's group can read: a copy is the
/// books, and the hash of every password. The group, because the owner is the
/// container's user, and the person whose folder it is has to be able to carry
/// the copies away.
fn private(path: &Path) -> std::io::Result<File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o640);
    options.open(path)
}

/// What a copy taken by hand is called: to the second, so two on a day are
/// two, and none of them one the daily copies are cleared out with.
fn name(why: &str) -> String {
    format!("austeris-{}{why}{}", Utc::now().format("%Y-%m-%d-%H%M%S"), keep::ENDING)
}

/// What is in a copy, as a person knows their books.
fn summary(rows: &Counts) -> String {
    let of = |table: &str| rows.get(table).copied().unwrap_or_default();
    let said = |count: u64, one: &str, many: &str| format!("{count} {}", if count == 1 { one } else { many });
    format!(
        "{}, {}, {} in all",
        said(of("identity.users"), "person", "people"),
        said(of("ledger.entries"), "entry", "entries"),
        said(rows.values().sum(), "row", "rows")
    )
}

/// A size the way a file manager says it.
pub fn in_bytes(bytes: u64) -> String {
    #[allow(clippy::cast_precision_loss, reason = "a size is read, not added up")]
    let size = bytes as f64;
    match bytes {
        0..1_000 => format!("{bytes} B"),
        1_000..1_000_000 => format!("{:.0} kB", size / 1e3),
        1_000_000..1_000_000_000 => format!("{:.1} MB", size / 1e6),
        _ => format!("{:.1} GB", size / 1e9),
    }
}

#[cfg(test)]
mod tests {
    use super::{Counts, in_bytes, summary};

    #[test]
    fn a_copy_is_told_by_what_a_person_would_count() {
        let rows: Counts = [
            ("identity.users".to_owned(), 1),
            ("ledger.entries".to_owned(), 1340),
            ("market.prices".to_owned(), 9),
        ]
        .into();
        assert_eq!(summary(&rows), "1 person, 1340 entries, 1350 rows in all");
        assert_eq!(summary(&Counts::new()), "0 people, 0 entries, 0 rows in all");
    }

    #[test]
    fn a_size_is_said_in_what_fits_it() {
        assert_eq!(
            [999, 84_300, 12_345_678, 43_210_000_000].map(in_bytes),
            ["999 B", "84 kB", "12.3 MB", "43.2 GB"]
        );
    }
}
