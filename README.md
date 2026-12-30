<p align="center"><img src="https://github.com/lacodda/austeris/raw/main/assets/banner.svg" alt="austeris - self-hosted home finance" width="720"></p>

> Self-hosted home finance for one person's whole picture: accounts and entries in several currencies, what you own and what you owe, and a portfolio of crypto and securities - on your own machine.

<p align="center">
  <a href="https://github.com/lacodda/austeris/actions"><img src="https://img.shields.io/github/actions/workflow/status/lacodda/austeris/ci.yml?style=flat-square" alt="CI"></a>
  <a href="https://github.com/lacodda/austeris/blob/main/LICENSE"><img src="https://img.shields.io/github/license/lacodda/austeris?style=flat-square" alt="License"></a>
</p>

## Why

A budgeting app knows what you spent. A spreadsheet knows what you own. Neither
knows both, and neither will tell you what you are actually worth this morning
across three currencies, a loan and a handful of coins.

austeris keeps one set of books for all of it - double-entry from the first day,
so every figure it shows is derived rather than typed. No balance is stored: an
account's balance is the sum of its lines, and a total across currencies names
the money it could not convert instead of quietly leaving it out.

<p align="center"><img src="https://github.com/lacodda/austeris/raw/main/assets/screenshot.png" alt="The entries of a made-up household in the austeris web interface" width="860"></p>

## What you get

- **Double entry, enforced by the database.** The lines of an entry sum to zero
  in every currency they touch, and PostgreSQL holds that rule at commit rather
  than trusting the code that usually writes.
- **One line from a receipt to the books.** `austeris add 45000 food lunch at
  the corner` - parsed by the service, so the terminal, the web page and the
  phone cannot read the same sentence differently.
- **Receipts read, not typed.** A Paraguayan receipt's XML - uploaded, given to
  `austeris import`, or dropped in a folder - becomes an entry with a line per
  item, its shop and the file itself; what it does not say is asked once. An
  exchange office's slip fills in an exchange from a photo, read on your own
  machine.
- **Several currencies, honestly.** A transfer, a split receipt and an exchange
  are all the same shape underneath; nothing is converted behind your back.
- **Trades whose money is in the books.** A buy on an exchange is a position
  in the portfolio and its cost in the ledger - one entry the trade keeps in
  step when it is changed or deleted. USDT on the exchange is money, valued at
  its rate; the coins are valued at the market's price, and a snapshot of any
  day is set beside now.
- **Books that agree with the bank.** Once a week, type in what the bank
  shows: the books follow it, the difference is posted where you can file it
  later, and the days with nothing recorded are named - which is where a
  difference usually is. Each account's balance day by day beside it.
- **Your whole picture, in one currency.** Everything you have less what you
  owe, day by day - money at its rate, coins at their price - what changed
  since you last looked, and what is free to spend each day until payday.
- **A web interface inside the binary.** Accounts and their total, entries split
  across categories, exchanges and held payments - in English or Russian, served
  by the installation itself. On a phone it installs to the home screen and
  opens onto recording: a typed line shown for what it means before it is saved,
  buttons for the coffee and the bus, yesterday's entry again with one press.
- **A REST surface that describes itself** at `/docs`, so a script of yours is a
  first-class client.
- **On your own machine, and not lost with it.** `docker compose up` and it is
  running; no account anywhere else. It copies the books every day and before
  every upgrade, each copy one file in a format that is written down, and one
  command puts it back. `austeris doctor` says what is not as it should be.

## Install

Requires Docker. The image is built for amd64 and arm64, so a Raspberry Pi is
a fine home for it - every service runs in one container.

```console
$ curl -o docker-compose.yml \
    https://raw.githubusercontent.com/lacodda/austeris/main/docker-compose.install.yml
$ printf 'COMPOSE_PROFILES=single\nPOSTGRES_PASSWORD=%s\n' "$(openssl rand -hex 24)" > .env
$ docker compose up -d
 Container austeris-db-1  Healthy
 Container austeris-austeris-1  Started
```

An installation with no accounts creates one and prints its password - once,
into the log:

```console
$ docker compose logs austeris

  An account was created, because this installation had none:

      email:    owner@austeris.local
      password: fcrokhchh87dcpaoquea

  This is the only time it is shown. Sign in and change it.
```

To look around before typing anything real, `AUSTERIS_DEMO=true` in `.env`
fills an empty installation with a made-up household - sign in as
`demo@austeris.local` / `austeris-demo`. A clone does that by default:
`docker compose up` builds from source and starts with the demo.

## A day in the life

```console
$ austeris login --email owner@austeris.local
password:
Signed in as owner@austeris.local. The session is kept in .../austeris/session.

$ austeris add 45000 food lunch at the corner
Recorded -45000 PYG on 2026-09-17 - lunch at the corner
```

`+` turns a line around (`austeris add +2500000 salary september`), `from` names
an account when you have more than one, `@` names who was paid, `#` adds a tag,
a leading `~` marks a card payment the bank still holds, and everything after
the category is the note. What it cannot know, it asks about rather than
guesses:

```console
$ austeris add 9000 yachts
Error: you have no category called `yachts`; create it first
```

Underneath, that one line is an entry with two sides - and so is a transfer, a
split receipt or an exchange. An entry that does not balance is refused, with
the gap named:

```console
{"status":400,"error":"Bad Request",
 "message":"the entry does not balance in PYG: the lines sum to -100",
 "code":"entry.unbalanced","params":{"currency":"PYG","sum":"-100"}}
```

Every endpoint, with its shape: **[the ledger reference](https://lacodda.github.io/austeris/reference/ledger/)**.

## Status

v0.20.0, early, with the books open: accounts, entries, holds and exchanges
in several currencies, receipts read from their files, a portfolio of trades
valued and snapshotted, with its lots, what each sale gained and what trading
fees took - the 2025 crypto tracker's records brought in by one command - each
entry's history and a trash for entries and trades, drafts sorted later and
many entries sorted at once, accounts reconciled with their bank in a minute
a week, and an overview of everything you have less what you owe, day by day
in one currency, from the command line, the API, a keyboard or a phone. It
keeps a copy of itself every day and takes one before an upgrade, puts either
back, and looks itself over when something is wrong.
Each version: [CHANGELOG](https://github.com/lacodda/austeris/blob/main/CHANGELOG.md).

## Documentation

**[lacodda.github.io/austeris](https://lacodda.github.io/austeris/)** - the API,
configuration, and how it is put together: microservices sharing one PostgreSQL
behind a single gateway, a schema per service, gRPC between them, money as
`NUMERIC` end to end. Architecture decision records are in
[`docs/adr/`](https://github.com/lacodda/austeris/tree/main/docs/adr).

Building it yourself:
[CONTRIBUTING.md](https://github.com/lacodda/austeris/blob/main/CONTRIBUTING.md).

## License

MIT (c) [Kirill Lakhtachev](https://lacodda.com)
