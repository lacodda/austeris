# 21. Reconciling an account with what its bank says

Date: 2026-12-07

## Status

Accepted. Builds on [0007](0007-entries-balance-by-construction.md),
[0013](0013-the-memory-of-an-entry.md) and
[0018](0018-drafts-batches-and-merged-counterparties.md).

## Context

The books drift from the money. A coffee paid in cash and never written
down, a bank fee nobody saw coming, a refund recorded twice: each week the
balance the books add up to and the one the bank shows part a little, and
nothing in the books says so. Catching it means looking at both side by
side, and once a week that has to take a minute, not an evening.

Three questions came with it:

- **What is a reconciliation?** The books already know the balance - it is
  the sum of the lines (ADR 0007) and never stored. What the person brings is
  something else: the number they read off the bank's app, or counted out of
  the wallet, on a day.
- **Where does the difference go?** An entry has two sides. The account is
  one; the other has to say something true about money that left without a
  record.
- **What does "reconciled" mean a week later?** A receipt for last Tuesday is
  recorded on Friday, a module restates a trade, an entry is deleted. The
  books of the reconciled day change, and a mark saying they were checked
  would then be about books that no longer exist.

## Decision

**A reconciliation is kept as what the person read**: an account, a day, the
balance at the end of it - the posted balance, held payments not taken off,
which is what a statement shows. It lives beside the books, in a table of its
own, not in them: the books' balance stays computed, and what was read off a
screen is a second fact about the account rather than a copy of the first.

**A difference is posted the same day, as an ordinary entry** between the
account and a category the ledger keeps for money the books missed - found by
purpose (`unaccounted`), made on first use as "Unaccounted", an expense, like
the exchange fees. Money that left without a record was spent, and a report
of spending that left it out would be wrong by exactly that much; money found
instead is less of it. The reconciliation remembers what the difference was
and which entry posted it. A difference of nothing posts nothing.

Not a draft: a difference nobody can explain would wait among the drafts for
ever, and the drafts are what a person comes back to sort. Not a side of its
own, as a conversion is: it is money spent or earned, and every report that
counts spending would need to learn a new side to count it. The entry is the
person's like any other - when they remember it was the market on Tuesday,
they file it there.

**Whether an account is reconciled is read, never stored.** The latest
reconciliation on or before the day asked about comes with every balance, and
with it `off_by`: the books' balance at the end of the reconciled day now,
less what was read. Zero is reconciled. Anything else is how far the books of
that day have moved since - and is shown as that, not hidden behind a tick.

**Nothing before a reconciled day is locked.** A module restates the money of
a trade whenever the trade changes (ADR 0015), and a receipt found late
belongs on the day it was paid; refusing either would push people to record
on the wrong day so as not to break a mark. The mark tells the truth instead.

**Taking a reconciliation back takes its difference with it**, in one
transaction, the entry to the trash (ADR 0013): a balance typed with a zero
too many posted money nobody lost, and undoing one without the other leaves
either a mark on books nobody checked or a loss that never happened.

**Two readings beside it.** An account's balance at the end of each day of a
window, from when its books begin, for a line of how it went. And the days on
which nothing at all was recorded - since the books began, today never, as it
is not over: a Tuesday with no entry is most often a Tuesday nobody wrote
down, and the screen that records offers to go back to it.

## Consequences

- `POST /ledger/accounts/{id}/reconciliations` records a reading and posts
  its difference; `GET` lists them with `off_by` each;
  `DELETE /ledger/reconciliations/{id}` takes one back. Balances carry
  `reconciled` - the latest on or before their day.
- `GET /ledger/accounts/{id}/balances` and `GET /ledger/gaps` are reads of
  the books; neither stores anything.
- A person with a root income category called "Unaccounted" is told so
  (`category.unaccounted_blocked`) when a difference has to be posted, as the
  exchange fees do, rather than having spending filed as income.
- Rolling back the migration is refused while reconciliations exist; the
  entries that posted their differences are ordinary entries and stay.
