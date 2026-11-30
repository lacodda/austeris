---
title: Dashboard
description: Everything a person has, less what they owe, in one currency - now and day by day - what changed since they last looked, free money until payday, and a month as a note.
---

Served by the gateway under `/api/v1/dashboard`, and only to a caller with a
session. It owns no money: it asks the ledger for what every account holds and
the portfolio for what the positions on them are worth, and adds them up
(ADR 0020). Every amount is a string in JSON, never a number.

## The person's currency

Every total of a person's is added up in one currency: the first screen, the
accounts screen's total, the history, the monthly note. Until they choose, it
is the one most of their open accounts are in.

### `GET /api/v1/dashboard/currency`

```json
{ "currency": "USD", "chosen": false }
```

### `PUT /api/v1/dashboard/currency`

```json
{ "currency": "PYG" }
```

Their history is forgotten and worked out again in the new currency, in the
background, each day at its own rates. Answers `400 currency.not_a_code` for
anything but a currency code.

## What a person is worth

### `GET /api/v1/dashboard`

The first screen, in the person's currency:

```json
{
  "chosen": true,
  "worth": { "on": "2026-11-30", "currency": "USD", "assets": "2109.6", "liabilities": "3000", "net": "-890.4", "left_out": ["XYZ"], "stale": false },
  "groups": [
    { "kind": "cash", "value": "100", "accounts": [
      { "account_id": "…", "name": "Wallet", "currency": "PYG", "balance": "590000", "converted": "100", "value": "100" }
    ] },
    { "kind": "crypto_wallet", "value": "1009.6", "accounts": [
      { "account_id": "…", "name": "Exchange", "currency": "USDT", "balance": "400", "converted": "399.6", "positions": "610", "value": "1009.6" }
    ] }
  ],
  "since": { "visit": "2026-11-27", "worth": { "on": "2026-11-27", "net": "-850", "…": "…" } },
  "payday": { "on": "2026-12-05", "days": 5, "available": "1100", "bills_total": "110", "per_day": "198", "currency": "USD", "bills": [] }
}
```

- **An account is worth its money at the ledger's rate and the positions on it
  at the portfolio's prices.** The money beside a position is the account's
  balance, so nothing is counted twice.
- **Owed is by value, not by kind.** An account worth less than nothing - a
  loan, a card's debt, an overdrawn bank account - is in `liabilities`; every
  other account is in `assets`. `net` is the one less the other.
- **What has no rate or price is named, not counted.** `left_out` lists the
  currencies with no rate, the tickers with no price, and `portfolio` when the
  module did not answer; each account says its own. `stale` says something is
  at a rate or price older than it stays current for.
- **Groups are the kinds of account**, each where its first account stands in
  the person's order ([Ledger](/austeris/reference/ledger/#accounts)). A closed
  account holding nothing is left out.
- `since` is what the person had at the end of the last day before today they
  opened the dashboard; absent the first time. `payday` is absent until they
  say when they are next paid.

Answers `503 dashboard.ledger_unavailable` when the ledger does not answer.

### `GET /api/v1/dashboard/worth`

What the person was worth at the end of each day, oldest first:

```json
{ "currency": "USD", "days": [
  { "on": "2026-11-28", "currency": "USD", "assets": "1150", "liabilities": "3000", "net": "-1850" }
] }
```

`from` and `to` choose the window; a year back to today when omitted.

A day is kept once it is worked out. Every hour today is taken again, and so are
the seven days before it - an expense recorded on Monday for Saturday changes
Saturday - and older days stay as they were taken. On a person's first visit
their history is worked out back to the start of their books, at most a year
back: the earlier of their first entry's day and the day their first account
was opened, so no year of opening balances is invented before it. A day missing
from the list is one not worked out yet; a chart draws it as a gap.

## Since you were last here

### `POST /api/v1/dashboard/visits`

Records that the person opened the dashboard today, and answers the last day
before today they did:

```json
{ "previous": "2026-11-27" }
```

A visit is a day, as the books keep days: five looks this morning are one
visit, and "since you were last here" is since the end of the last day before
today. The first visit also starts the person's history.

What came in and went out since then is the ledger's
[totals](/austeris/reference/ledger/#totals) from the day after the visit, in the
person's currency; how far the worth moved includes what prices and rates did.

## Until payday

What is free to spend each day until the next pay: what the **cash, bank and
card** accounts have available - their money less what is held on them - less
the bills due from today to payday, over the days left. A deposit, a broker's
account or a wallet is money put away, not money to live on. Said by hand until
regular income knows the day.

### `PUT /api/v1/dashboard/payday`

```json
{ "on": "2026-12-05", "amount": "1500", "currency": "USD" }
```

`on` is today or later (`400 payday.passed`). `amount` is what is expected,
optional, and comes with its `currency` (`400 payday.amount_without_currency`).

### `DELETE /api/v1/dashboard/payday`

Forgets the payday and its bills. `404 payday.not_set` when none was said.

### `POST /api/v1/dashboard/payday/bills`

```json
{ "name": "Rent", "amount": "100", "currency": "USD", "due_on": "2026-12-01" }
```

A bill in another currency is converted at today's rate. A bill due before
today or after payday is listed and not counted. Answers `409 payday.not_set`
when there is no payday for it to come before, `400 bill.name_required` and
`400 amount.not_positive` for what they say.

### `DELETE /api/v1/dashboard/payday/bills/{id}`

`404 bill.not_found` when the person has no such bill.

## A month as a note

```
austeris summary
austeris summary --month 2026-11 --md --to ~/vault/Money
```

Prints last month - what the person was worth at its end and how far that
moved since the month before, what came in and went out, spending by top-level
category, and each account at the month's end - in their currency. A month
still under way is counted up to today and says so.

`--md` writes it as `YYYY-MM.md`, with the figures in its front matter, into
`--to` or the folder `AUSTERIS_SUMMARY_DIR` names - a vault's, say - and only
when asked: nothing writes notes on its own. Like `austeris add` it talks to the
installation at `AUSTERIS_URL` under the session `austeris login` keeps.
