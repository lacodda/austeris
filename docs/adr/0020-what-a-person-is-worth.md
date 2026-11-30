# 20. What a person is worth, and the days behind it

Date: 2026-11-30

## Status

Accepted. Builds on [0001](0001-microservices-with-guardrails.md),
[0009](0009-conversions-and-official-rates.md) and
[0015](0015-the-portfolio-and-the-money-it-moves.md).

## Context

The first screen has to answer "how much do I have", "where does it go" and
"what changed" in one currency. Every piece of the answer already existed and
none of them met:

- **The money and the positions live in two services.** An account's balance
  is the ledger's; what the coins bought with it are worth is the portfolio's.
  The ledger knows no module (ADR 0001), and the portfolio knows only the
  accounts positions are held on.
- **A crypto wallet had no rate.** The ledger converts at rates it keeps
  (ADR 0009), and only the central banks' tables reached it. A wallet kept in
  BTC, or an exchange's cash in USDT, stayed out of every total even when the
  market had a price.
- **Totals were per currency.** A year of spending in guaranies and dollars
  could not be one number, and converting it at today's rate is converting
  money nobody spent.
- **A history needs a past.** "Worth day by day" is a figure for every day,
  and the books know only what is true now about every day.

## Decision

**A service of its own, `dashboard`, that owns no money.** It asks the
ledger for the money on every account (`GetBalances`, converted) and the
portfolio for what the positions on each account are worth - a new contract,
`portfolio.v1.GetWorth`, positions only, so the money beside them is counted
once, as the account's balance. An account counts by what it is worth, not by
its kind: worth less than nothing - a loan, a card's debt, an overdraft - it is
a liability; otherwise an asset. A portfolio that does not answer leaves its
positions out by name; a ledger that does not answer is no worth at all. The
dashboard is no module: it posts nothing, and has no switch.

**The person's currency is the dashboard's.** Every total of theirs - the
first screen, the accounts screen, the history, the monthly note - is added up
in one currency, chosen once; until it is, the one most of their open
accounts are in.

**A history is kept, a day per row.** Each hour, today is taken again, and so
are the seven days before it, which entries recorded late still change; older
days are kept as they were taken. A person's first visit has their history
worked out back to the start of their books - the earlier of their first
entry's day and their first account's opening, which `GetBalances` now says
(`since`) - at most a year back: arriving late loses nothing, and no year of
opening balances is invented before the books begin. One history, in one
currency: choosing another forgets it and works it out again, each day at its
own rates.

**"Since you were last here" is since the last day before today the person
opened the dashboard**: a day, as the books keep days, so five looks this
morning do not make every change "since a minute ago".

**The days crypto closed at are the ledger's rates.** The market hands each
ended UTC day's last crypto price to the ledger over `RecordRates` - every day
it has prices for once per start, the last week on each refresh. Only closes:
the ledger never replaces a rate it has for a day, so an intraday price would
freeze the day at its first hour. A price said by hand goes as `manual-price`,
since `manual` in the ledger is a rate a person typed there. USDT reaches
dollars the same way, with nobody typing a rate.

**Totals in one currency are each line at the rate of its own day.**
`/ledger/totals?currency=` and the new `/ledger/cashflow` sum per group,
currency and day, then convert each day at that day's rate, loaded once for
the window. Money with no rate on its day is named, never counted as nothing.

**The order of accounts is one number.** Each account has a position; the
groups - one per kind - stand where their first account stands. Moving a group
is moving its accounts, and there is no second order to disagree with the
first.

**Free money until payday is said by hand.** The day and what is expected,
and the bills due before it, until regular income knows them: what the cash,
bank and card accounts have available, less the bills due from today to
payday, over the days left.

## Alternatives

**Net worth in the ledger, with modules pushing what their holdings are
worth.** No new service. But the ledger would keep a second, module-written
figure beside its own balances, freshened only as often as each module
remembered to push - and a history would still need someone to take it.

**A history worked out on every read.** Never stale. But a year of days is a
year of valuations, each asking the market for every position's price at that
day's end - seconds on a Pi for a line on the first screen.

**Days kept as taken, never again.** Simple, and wrong every Monday: an
expense recorded for Saturday would never reach Saturday.

**Groups of accounts a person names.** "Savings" across a deposit and a bank
account. But kind already says what an account is - and whether a balance is
owed - and a second classification beside it is two answers to one question.
A person's own groups can come when households need them.

**The person's currency in identity.** Closer to the person, but it would be a
setting no identity concern reads, and every reader of it is a report.

## Consequences

- A new schema, `dashboard`, and a service registered as one; the portfolio
  serves gRPC.
- The ledger's `GetBalancesResponse` gains `since`; `ListAccounts` answers in
  the person's order.
- `/api/v1/dashboard`, `/api/v1/ledger/cashflow`, `PUT
  /api/v1/ledger/accounts/order`; `/api/v1/ledger/totals` takes `currency`.
- The accounts screen's total follows the person's currency rather than a
  choice remembered per browser.
- `austeris summary` writes a month as a note from the same figures.
