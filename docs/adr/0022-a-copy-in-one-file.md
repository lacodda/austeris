# 22. A copy of the installation in one file

Date: 2026-12-30

## Status

Accepted. Builds on [0001](0001-microservices-with-guardrails.md),
[0005](0005-one-binary-many-services.md) and
[0013](0013-the-memory-of-an-entry.md).

## Context

Until now a copy of the books was `pg_dump`, run by a script in the repository
over `ssh`. It is a good copy for whoever has the script, a PostgreSQL client of
the server's version and the habit. Somebody who installed austeris with four
lines has none of them, and nothing ever told them so.

Three things about these books shape the answer:

- **They live in six schemas**, each with a version of its own and an owner that
  migrates it. A dump taken at one set of versions and loaded at another either
  fails or, worse, loads.
- **The database guards them.** Writing an entry records its history, orders the
  accounts, retires an alias. A copy put back through those triggers is another
  installation: every entry created today, by nobody.
- **They are kept for years.** The file outlives the version that wrote it, and
  may outlive austeris.

## Decision

**`austeris backup` and `austeris restore`, in the binary that is there already.**
JSON Lines in gzip, described on the documentation site as a contract: the first
line names the version of each schema, a line per row, and a last line with the
number of rows and the SHA-256 of everything before it. Amounts are strings.
Whoever wants their data out of austeris reads it with ten lines of any
language, and that is worth more in a copy of one's money than a smaller file.

**What is copied is read from the database's catalogue**, not from a list. Only
what is *not* copied is written down, two tables, each with its reason. A table
added next year is in the copies from its first day.

**Everything is read in one transaction** that sees one moment. This is the one
place austeris reads across schemas, and it reads them as an operator does, not
as a service: no query joins two of them, and what a row means is nobody's
business here.

**A copy goes back in at the version it was taken at.** The schemas are made up
to the versions the first line names, the rows go in, and the migrations written
since run over them. The other way - old rows into new tables - would need every
migration written twice, once for a database and once for a file.

**It is put together beside what is there**, in schemas called `<name>_incoming`,
and swapped in within one transaction. PostgreSQL makes and drops a schema
transactionally, so there is no moment at which half of an installation is
there, and nothing to undo when something fails: it is dropped, and the books
were never touched. Migrations cannot run inside that transaction - each has its
own - which is why there is a place for them to run first.

**The triggers are off while the rows go in, and the rule that makes it a ledger
is asked for afterwards**: every entry balances, or the copy is refused. The
references between tables stay on guard throughout.

**The installation keeps copies by itself**: one a day, and one before an upgrade
that will change the database. When that one cannot be kept, austeris refuses to
start rather than migrating without it.

## Consequences

- A migration may not name its own schema, and none does: it runs in
  `ledger_incoming` as well as in `ledger`. The tests restore every schema, so
  one that does goes red.
- A copy of an installation with a gigabyte of photos is a third larger than the
  photos while it is being read, and about their size on the disk.
- With a container per service nothing holds every schema as it starts, so the
  copy before an upgrade is a command there rather than a certainty.
- Sessions are not carried. Everybody signs in after a restore; nobody whose
  session was ended is signed in by one.
- `pg_dump` still works, and `tools/stand/` still uses it: a copy made by
  something else entirely is worth having beside this one.
