---
title: Doctor
description: What an operator would go and look at, looked at in one command.
---

`austeris doctor` looks an installation over and says what it found, a line
each. It changes nothing.

```console
$ docker compose exec austeris austeris doctor
austeris 0.20.0

  ok    services  identity, ledger, market, imports, portfolio and dashboard answer
  ok    database  PostgreSQL 18.1, 14.2 MB of books
  ok    schemas   all 6 where this version wants them
  ok    books     every entry balances
  ok    rates     current for every currency kept beside another
  note  prices    coinmarketcap: off, AUSTERIS_CMC_API_KEY is not set
  ok    prices    bcp: the newest is of 2026-12-30 00:00 UTC
  ok    prices    cbr: the newest is of 2026-12-30 00:00 UTC
  ok    copies    the newest is of 2026-12-30, in /backups
  ok    slips     read from photos by Tesseract: eng+spa
  ok    inbox     receipts are taken in from /inbox
  ok    disk      21.4 GB free
  ok    memory    2.5 GB available

Nothing to do.
```

With a container per service, ask in the one that reads the whole database:

```console
$ docker compose --profile split exec backup austeris doctor
```

## What a line means

| | |
| --- | --- |
| `ok` | As it should be. |
| `note` | Somebody's choice: a module switched off, a price source with no key. |
| `warn` | Works now, and will not for ever: a source that went quiet, a copy that was not taken, a disk nearly full. |
| `FAIL` | Does not work. The command ends with an error, so a script can ask it. |

## What is looked at

| | |
| --- | --- |
| `services` | Whether every service answers and has its part of the database ready, as the gateway sees it. |
| `version` | Said only when the austeris that is running is not the one asked: a new image pulled, and the old container still there. |
| `database` | Whether PostgreSQL can be reached, which it is - 15 or newer - and how much is in it. |
| `schemas` | Whether each part of the database is where this version wants it. Behind is brought up at the next start; ahead means a newer austeris has been here, and an older one must not write to it. |
| `books` | Whether the lines of every entry add up to nothing. The database takes no entry that does not, so one that is there got in around it. |
| `rates` | Whether every currency you keep beside another has a rate from the last four days. Totals across currencies use the newest there is, and leave out what has none. |
| `prices` | When each source last said anything. A source is asked every hour; what it answered is in the log. |
| `copies` | When the books were last [copied](/austeris/reference/backup/). |
| `slips`, `inbox` | Whether photos of exchange slips can be read, and the folder receipts are dropped in. |
| `disk`, `memory` | What is left. Memory is read on Linux only. |

## A report for an issue

```console
$ docker compose exec austeris austeris doctor --report - > report.md
```

The same findings as Markdown, to paste into an
[issue](https://github.com/lacodda/austeris/issues/new) as they are. Nothing of
yours is in it: no name, address, amount, path or entry, no currency you keep
money in, and no value of a setting that could say one - only that it is set.

## From a script

```console
$ curl http://127.0.0.1:8084/api/v1/installation
{"version":"0.20.0","services":[{"name":"identity","ready":true},{"name":"ledger","ready":true}]}
```

Which austeris it is, and whether each service it runs can serve. It needs no
session, like the health probes: it says nothing about anybody's books. `/readyz`
is about the process that answers it, and is what a container is judged by.
