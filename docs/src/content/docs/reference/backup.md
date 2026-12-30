---
title: Copies and restoring
description: The whole installation as one file, kept every day - and how to put one back.
---

A copy of an installation is one file: the accounts, every entry and its
history, the trash, the receipts and photos kept with them, the trades, the
prices, the people. It is written and read by austeris itself, so there is no
PostgreSQL client to install first, and a copy taken by an old version goes
into a new one.

## The ones it keeps by itself

The install file has austeris keep copies in a volume of its own, `backups`:

- **one a day**, taken within an hour of midnight UTC, or of the machine being
  switched on;
- **one before an upgrade**, when the new version is about to change the
  database. If that copy cannot be kept, the new version does not start, and
  says why: a full disk is no state to change your books in.

The newest fourteen days stay, the first copy of each of the last twelve
months, and the last three from before an upgrade. Files with other names are
never touched.

```console
$ docker compose exec austeris ls /backups
austeris-2026-12-01.jsonl.gz
austeris-2026-12-29.jsonl.gz
austeris-2026-12-30-before-0.20.0.jsonl.gz
austeris-2026-12-30.jsonl.gz
```

A copy on the same disk as the books is no help when the disk goes. To have
them where your own backups reach, give them a folder - made once, writable by
the group the container joins, and passing that group on to the files:

```console
$ mkdir backups && chmod g+ws backups
$ echo 'AUSTERIS_BACKUPS=./backups' >> .env
$ docker compose up -d
```

With a container per service, the `backup` container keeps the daily copies,
and shows as unhealthy in `docker compose ps` when the newest is over two days
old. The one before an upgrade is yours to take there, because each service brings
its own part of the database up as it starts:

```console
$ docker compose --profile split run --rm backup backup
```

## Taking one now

```console
$ docker compose exec austeris austeris backup
Copied 1 person, 1340 entries, 9812 rows in all.
  /backups/austeris-2026-12-30-141205.jsonl.gz (412 kB), read back and whole
  Everything you keep in austeris is in it, unencrypted: keep it where you would keep the books.
```

`austeris backup` takes a file or a folder to write to; `-` writes to stdout,
which is the short way off the machine:

```console
$ ssh server 'cd /srv/austeris && docker compose exec -T austeris austeris backup -' > austeris.jsonl.gz
```

Older versions of PowerShell rewrite what goes through `>`; there, copy the file
out instead: `docker compose cp austeris:/backups .`

Everything is read at one moment, so an entry recorded meanwhile is in the copy
whole or not at all, and austeris keeps running. The file is read back before it
gets its name: what is called a copy is one.

## Putting one back

austeris must not be running on the database meanwhile. On a new machine, with
the compose file and `.env` in place:

```console
$ docker compose run --rm -T austeris restore - < austeris.jsonl.gz
Restored 1 person, 1340 entries, 9812 rows in all.
  as it was 2026-12-30 14:12 UTC in austeris 0.20.0, now at 0.20.0
  Start austeris, and sign in: nobody's session is in a copy.
$ docker compose up -d
```

Over an installation that is there, it is refused until you say `--replace`:

```console
$ docker compose stop austeris
$ docker compose run --rm austeris restore --replace /backups/austeris-2026-12-29.jsonl.gz
Copied aside what was there: /backups/austeris-2026-12-30-150311-before-restore.jsonl.gz
Restored 1 person, 1338 entries, 9790 rows in all.
$ docker compose up -d
```

The copy is put together beside what is there and takes its place in one step
at the end. A file cut short, a disk that fills up or a machine switched off
halfway leaves the installation as it was.

`austeris restore --check <file>` says whether a copy is whole and what is in
it, and needs no database.

**A copy from an older version** goes in as it was, and then through every
migration written since - the road the installation it came from would have
taken. **A copy from a newer version** is refused: this one has no place for
everything that is in it.

## What is not in it

- **Sessions.** Whoever was signed in signs in again: a session ended since the
  copy was taken must not be good again because the copy is back.
- **Failed sign-ins**, counted for a quarter of an hour.
- **The settings of the installation** - `.env`, the compose file, the key of a
  price source. They are not in the database, and the database password has no
  business in a file about money.

The password of every person is in it as an Argon2 hash, never as itself. All
the rest is plain: whoever has the file can read the books.

## The file

The format is a promise: a program of yours may read it, and a later austeris
reads what this one wrote. It is JSON Lines, UTF-8, compressed with gzip; an
unpacked file is taken as well.

**The first line** says what it is:

```json
{"format":"austeris-backup","version":1,"austeris":"0.20.0","taken_at":"2026-12-30T14:12:05.120Z","schemas":{"identity":20260901120001,"ledger":20261207100001}}
```

| Field | Meaning |
| --- | --- |
| `format` | Always `austeris-backup`. |
| `version` | The version of the shape described here. It changes when a reader of the last one would misread the new one - never for a new table or column. |
| `austeris` | The version that wrote it. |
| `taken_at` | The moment everything in it was read at, UTC. |
| `schemas` | The schemas it carries and the newest migration applied to each: which tables and columns to expect. |

**Then a line per row**, a table at a time, each table after the ones its rows
refer to:

```json
{"table":"ledger.entry_lines","row":{"id":"5b0c...","entry_id":"91f2...","side":"account","amount":"-45000","currency":"PYG"}}
```

- `table` is the schema and the table, `row` every column of it by name.
- An amount, a quantity, a price or a rate is a decimal **as a string**: a JSON
  number is a float to most readers, and a float is not money.
- A file - a receipt, a photo - is base64 in one string.
- A date is `YYYY-MM-DD`; an instant is ISO 8601 with its offset, always
  `+00:00`.
- A column the database derives from others is left out, and an empty value is
  `null`.

**The last line** counts what came before it:

```json
{"end":{"rows":{"ledger.entries":1340,"ledger.tags":0},"sha256":"9b1f..."}}
```

`rows` has every table carried, an empty one with `0`. `sha256` is the digest of
every byte before this line, unpacked. A copy without this line was cut short,
and one that does not match it was changed; `austeris restore` takes neither.

So the names of your accounts, from a copy and with nothing but `jq`:

```console
$ zcat austeris.jsonl.gz | jq -r 'select(.table == "ledger.accounts") | .row.name'
```
