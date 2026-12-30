//! What a copy looks like on disk: the contract `docs/reference/backup` writes
//! down for anybody reading one with something other than austeris.
//!
//! JSON Lines, gzipped. The first line says what the file is and which version
//! of each schema it was taken at. Then a line per row, tables in an order
//! where nothing points at a row that has not come yet. The last line counts
//! the rows of every table and carries the SHA-256 of all the bytes before it
//! - so a file cut short, or changed since, is refused rather than believed.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Cursor, Read, Write};

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use flate2::Compression;
use flate2::bufread::MultiGzDecoder;
use flate2::write::GzEncoder;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};

/// What the first line says the file is.
const FORMAT: &str = "austeris-backup";

/// The version of the shape below. It moves when a reader of the last one
/// would misread the new one, and never for a new table or column: those are
/// what the schema versions are for.
const VERSION: u32 = 1;

/// The first line: what this is, and what it was taken from.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Header {
    /// Always `austeris-backup`.
    pub format: String,
    /// The version of the file's shape.
    pub version: u32,
    /// The austeris that wrote it.
    pub austeris: String,
    /// When, by the clock of the machine that wrote it.
    pub taken_at: DateTime<Utc>,
    /// The newest migration applied to each schema carried.
    pub schemas: BTreeMap<String, i64>,
}

impl Header {
    /// The first line of a copy taken now.
    #[must_use]
    pub fn new(schemas: BTreeMap<String, i64>, taken_at: DateTime<Utc>) -> Self {
        Self {
            format: FORMAT.to_owned(),
            version: VERSION,
            austeris: env!("CARGO_PKG_VERSION").to_owned(),
            taken_at,
            schemas,
        }
    }
}

/// How many rows of each table a copy carries, by `schema.table`.
pub type Counts = BTreeMap<String, u64>;

/// A line after the first: a row, or the end.
#[derive(Deserialize)]
struct Line<'a> {
    #[serde(default)]
    table: Option<String>,
    #[serde(borrow, default)]
    row: Option<&'a RawValue>,
    #[serde(default)]
    end: Option<End>,
}

/// The last line's contents.
#[derive(Serialize, Deserialize)]
struct End {
    rows: Counts,
    sha256: String,
}

/// A copy being written.
pub struct Writer<W: Write> {
    out: GzEncoder<W>,
    hash: Sha256,
    rows: Counts,
}

impl<W: Write> Writer<W> {
    /// Writes the first line.
    ///
    /// # Errors
    ///
    /// When the file cannot be written.
    pub fn begin(out: W, header: &Header) -> Result<Self> {
        let mut writer = Self {
            out: GzEncoder::new(out, Compression::default()),
            hash: Sha256::new(),
            rows: Counts::new(),
        };
        writer.line(&serde_json::to_string(header)?)?;
        Ok(writer)
    }

    /// Says a table is carried, rows or none: a table that was empty and a
    /// table nobody copied must not look the same.
    pub fn table(&mut self, table: &str) {
        self.rows.entry(table.to_owned()).or_default();
    }

    /// Writes one row, given as the JSON object it is.
    ///
    /// # Errors
    ///
    /// When the file cannot be written.
    pub fn row(&mut self, table: &str, row: &str) -> Result<()> {
        // A line is a row: whitespace between tokens is all a newline can be
        // inside a JSON object, strings escape theirs.
        let row = if row.contains('\n') { row.replace('\n', " ") } else { row.to_owned() };
        self.line(&format!("{{\"table\":{},\"row\":{row}}}", serde_json::to_string(table)?))?;
        *self.rows.entry(table.to_owned()).or_default() += 1;
        Ok(())
    }

    /// Writes the last line and hands back what the file was written to.
    ///
    /// # Errors
    ///
    /// When the file cannot be written.
    pub fn finish(mut self) -> Result<(W, Counts)> {
        let end = serde_json::json!({ "end": End { rows: self.rows.clone(), sha256: hex(self.hash.clone()) } });
        self.line(&end.to_string())?;
        Ok((self.out.finish().context("writing the copy")?, self.rows))
    }

    fn line(&mut self, line: &str) -> Result<()> {
        self.hash.update(line.as_bytes());
        self.hash.update(b"\n");
        self.out.write_all(line.as_bytes()).context("writing the copy")?;
        self.out.write_all(b"\n").context("writing the copy")
    }
}

/// A copy being read.
pub struct Reader {
    input: Box<dyn BufRead + Send>,
    line: String,
    hash: Sha256,
    rows: Counts,
    header: Header,
}

impl Reader {
    /// Reads the first line of a copy, gzipped or already unpacked.
    ///
    /// # Errors
    ///
    /// When the input is not an austeris copy, or one of a shape this austeris
    /// does not know.
    pub fn open(input: impl Read + Send + 'static) -> Result<Self> {
        let mut input = BufReader::new(input);
        let mut start = Vec::new();
        input.by_ref().take(2).read_to_end(&mut start).context("reading the copy")?;
        let packed = start == [0x1f, 0x8b];
        let whole = Cursor::new(start).chain(input);
        let mut input: Box<dyn BufRead + Send> = if packed {
            Box::new(BufReader::new(MultiGzDecoder::new(whole)))
        } else {
            Box::new(whole)
        };

        // Not the whole input when it is something else entirely: a first line
        // that is not found within a page is not ours.
        let mut line = String::new();
        input
            .by_ref()
            .take(64 * 1024)
            .read_line(&mut line)
            .context("this is not an austeris copy: its first line cannot be read")?;
        let header: Header = serde_json::from_str(&line).context("this is not an austeris copy: its first line does not say so")?;
        if header.format != FORMAT {
            bail!("this is not an austeris copy: it says it is `{}`", header.format);
        }
        if header.version > VERSION {
            bail!(
                "this copy was written by austeris {}, in a shape this one ({}) does not know; restore it with that version or a newer one",
                header.austeris,
                env!("CARGO_PKG_VERSION")
            );
        }

        let mut hash = Sha256::new();
        hash.update(line.as_bytes());
        Ok(Self {
            input,
            line,
            hash,
            rows: Counts::new(),
            header,
        })
    }

    /// What the copy says about itself.
    #[must_use]
    pub fn header(&self) -> &Header {
        &self.header
    }

    /// How many rows of each table have come; once the copy has ended, with
    /// the tables that were empty.
    #[must_use]
    pub fn counts(&self) -> &Counts {
        &self.rows
    }

    /// The next row and its table, or `None` once the copy has ended whole:
    /// its last line read, and what it says matching what came before it.
    ///
    /// # Errors
    ///
    /// When a line cannot be read, the copy ends before its last line, or what
    /// came is not what was written.
    pub fn next_row(&mut self) -> Result<Option<(String, &RawValue)>> {
        self.line.clear();
        let read = self.input.read_line(&mut self.line).context(CUT_SHORT)?;
        if read == 0 {
            bail!("{CUT_SHORT}");
        }

        let line: Line<'_> = serde_json::from_str(&self.line).with_context(|| format!("{CUT_SHORT}: a line of it is not one of a copy's"))?;
        match line {
            Line {
                table: Some(table),
                row: Some(row),
                end: None,
            } => {
                self.hash.update(self.line.as_bytes());
                *self.rows.entry(table.clone()).or_default() += 1;
                Ok(Some((table, row)))
            }
            Line {
                table: None,
                row: None,
                end: Some(end),
            } => {
                let counted = end.rows.iter().filter(|(_, rows)| **rows > 0).eq(self.rows.iter());
                if !counted || end.sha256 != hex(self.hash.clone()) {
                    bail!("the copy is not the one that was written: its rows do not add up to what its last line says. Take another");
                }
                // The tables that were empty are known only from the last line.
                self.rows = end.rows;
                Ok(None)
            }
            _ => bail!("{CUT_SHORT}: a line of it is neither a row nor the end"),
        }
    }

    /// Reads to the end, keeping nothing: whether the copy is whole.
    ///
    /// # Errors
    ///
    /// As [`Reader::next_row`].
    pub fn check(mut self) -> Result<(Header, Counts)> {
        while self.next_row()?.is_some() {}
        Ok((self.header, self.rows))
    }
}

const CUT_SHORT: &str = "the copy is cut short or damaged";

fn hex(hash: Sha256) -> String {
    use std::fmt::Write as _;
    hash.finalize().iter().fold(String::with_capacity(64), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Read};

    use super::{Header, Reader, Writer};

    /// A copy of two rows and an empty table.
    fn copy() -> Vec<u8> {
        let header = Header::new([("ledger".to_owned(), 7)].into(), chrono::Utc::now());
        let mut writer = Writer::begin(Vec::new(), &header).expect("the first line");
        writer.table("ledger.accounts");
        writer.row("ledger.accounts", r#"{"name":"Cash","opening":"45000.1"}"#).expect("a row");
        writer.row("ledger.accounts", "{\"name\":\n\"Bank\"}").expect("a row");
        writer.table("ledger.tags");
        writer.finish().expect("the last line").0
    }

    fn unpacked(copy: &[u8]) -> String {
        let mut text = String::new();
        flate2::read::GzDecoder::new(copy).read_to_string(&mut text).expect("gzip");
        text
    }

    fn check(copy: impl Into<Vec<u8>>) -> Result<super::Counts, String> {
        Reader::open(Cursor::new(copy.into()))
            .and_then(Reader::check)
            .map(|(_, rows)| rows)
            .map_err(|error| format!("{error:#}"))
    }

    #[test]
    fn what_was_written_is_what_is_read() {
        let mut reader = Reader::open(Cursor::new(copy())).expect("a copy");
        assert_eq!(reader.header().schemas["ledger"], 7);
        let (table, row) = reader.next_row().expect("a line").expect("a row");
        // The digits as they were written, not as a float would have them.
        assert_eq!((table.as_str(), row.get()), ("ledger.accounts", r#"{"name":"Cash","opening":"45000.1"}"#));
        assert!(reader.next_row().expect("a line").is_some());
        assert!(reader.next_row().expect("the end").is_none());

        let rows = check(copy()).expect("a whole copy");
        assert_eq!((rows["ledger.accounts"], rows["ledger.tags"]), (2, 0));
    }

    #[test]
    fn a_copy_unpacked_by_hand_is_still_a_copy() {
        assert!(check(unpacked(&copy())).is_ok());
    }

    #[test]
    fn a_copy_cut_short_is_refused_wherever_it_was_cut() {
        let whole = copy();
        assert!(check(&whole[..whole.len() - 12]).expect_err("cut in the gzip").contains("cut short"));

        // Cut between two lines: every line there is good, and the end is not.
        let text = unpacked(&whole);
        let lines: Vec<&str> = text.lines().collect();
        for kept in 1..lines.len() {
            let cut = lines[..kept].join("\n") + "\n";
            assert!(check(cut).expect_err("no last line").contains("cut short"), "kept {kept} lines");
        }
    }

    #[test]
    fn a_copy_changed_since_is_refused() {
        let text = unpacked(&copy());
        assert!(
            check(text.replace("45000.1", "95000.1"))
                .expect_err("another amount")
                .contains("not the one that was written")
        );
        let without_a_row: String = text.split_inclusive('\n').filter(|line| !line.contains("Cash")).collect();
        assert!(check(without_a_row).expect_err("a row less").contains("not the one that was written"));
    }

    #[test]
    fn something_else_is_said_to_be_something_else() {
        for other in ["", "PGDMP", "{\"format\":\"another-backup\",\"version\":1}\n", "[1,2,3]\n"] {
            assert!(check(other).expect_err(other).contains("not an austeris copy"), "{other}");
        }
        let newer = unpacked(&copy()).replacen("\"version\":1", "\"version\":2", 1);
        assert!(check(newer).expect_err("a newer shape").contains("a newer one"));
    }
}
