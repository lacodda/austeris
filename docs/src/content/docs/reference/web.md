---
title: Web interface
description: The screens served at the root of every installation - the overview, recording from a phone, accounts and reconciling them, entries, exchanges, held payments, receipts, history and the trash.
---

Every installation serves its web interface at its own root: open
`http://127.0.0.1:8084` (or wherever the gateway is published) and sign in with
the same email and password the command line uses. The interface is compiled
into the binary, so there is nothing else to install, and it can never be from
another version than the server.

## Overview

The first screen: everything you have, less what you owe, in your currency
([Dashboard](/austeris/reference/dashboard/)).

- **Net worth**, what it is made of - assets and what is owed - and how far it
  moved in thirty days, with a line of every day behind it for three months or
  a year. A figure that is owed more than held carries a mark, not only a
  colour; what has no rate or price is named under it.
- **Since** the last day you looked: what came in, what went out, and how far
  your worth moved - prices and rates included.
- **Until payday**: say when you are next paid and what you expect, add the
  bills due before it, and see what is free to spend each day. A bill due
  before today or after payday is listed, struck through, and not counted.
- **Money in and out** by month: what was spent and what was earned as two rows
  of columns on one scale, a month with nothing recorded as a gap, and the last
  three months as figures with what was left signed.
- **Where it went**, this month, last month or twelve, by top-level category -
  a child's money under its root - or by tag, each as an amount, a share and a
  bar.
- **Accounts** by kind, in the order you keep them; **Arrange** opens the
  accounts screen.

The currency in the corner is the one every total of yours is added up in -
here, on the accounts screen, and in the history, which is worked out again in
it.

## Record

What was just spent, where it was spent - the screen built for a phone.

**The account and the day** are chosen above the line and stay while several
things are recorded: a line that names no account is recorded against the one
chosen, on the day chosen. The account is remembered in this browser. With more
than one open and none chosen yet, none is - a line without `from` is then
asked about rather than posted somewhere nobody agreed on.

**Nothing recorded on** names the days of the past week - today left out, it
is not over - with not a single entry on any account. A day with nothing on it
is most often a day nobody wrote down; pressing one makes it the day the next
line is recorded on. Nothing is shown when every day has something.

**The line** is the [one-line entry](#one-line). While it is typed, the server
works it out without recording it, and what it would record shows under the
field: the amount with its sign, the category, the account, who, which tags, and
which of them would be created - or why it cannot be recorded yet, in the
interface's language.

**Buttons** record a payment with one press. Make one from any entry: open it
and choose **Make a button**, name it, and say whether it keeps the amount - the
bus - or asks for it each time - the supermarket. One that asks opens a sheet
with the number keypad and nothing else. **Edit** renames them, gives or takes
away their amount, moves them up and down, and deletes them; the entries they
recorded stay.

**Today** lists what was recorded today, and below it **yesterday** - or the
last day before today that has anything on it. Each entry opens from its row,
and the arrows beside it record it again on the day chosen.

Every recording says so in a note with **Undo**, which takes the entry it just
made back - to [the trash](#the-trash), like any deletion. The same entry recorded twice within a minute - a double tap, a press
again because nothing seemed to happen - is asked about: **record a second**, or
keep the one already recorded.

### On a phone's home screen

Open the installation in the phone's browser and add it to the home screen
(*Install app* on Android, *Share → Add to Home Screen* on iPhone). It then
opens full screen, straight onto **Record**, with the theme's colour in the
status bar. Over the network it needs the installation's address to be HTTPS,
which a reverse proxy in front of the gateway gives it.

## Accounts

What every account holds today, as its bank would say it, and what that adds up
to in one currency. The total names the currencies it could not convert and
the ones it converted at an old rate, rather than quietly leaving them out.
The currency of the total, chosen in the corner, is the one every total of
yours is added up in, the overview's too.

Accounts are listed by kind, in the order you keep them. An account's menu
moves it up or down within its kind; a kind's menu moves the whole group, with
all its accounts.

**Available** appears when money is held: a card payment the bank has not
posted yet is already gone from what can be spent, not yet from the balance.

**New account** asks for a name, a kind, a currency (`PYG`, `USD` - or a
coin's code, such as `BTC`) and what was in it before. Closing an account takes
it out of the lists of where money can go and keeps its entries; it can be
reopened. An account's name opens [its page](#an-account); its menu also
shows its entries.

Under an account that was reconciled, **Reconciled 30 Nov** - or, when the
books of that day have changed since, by how much, with a mark.

### An account

What it holds, whether that was checked against the bank, and its balance at
the end of each day over a month, a quarter or a year, starting no earlier than
the account itself.

**Reconcile** is the weekly minute that keeps the books true: type in what the
bank's app or statement shows (or what is counted out of the wallet) and the
day it was read, today by default. Before anything is posted the dialog shows
what the books say that day and how far apart the two are, and names the days
since the last reconciliation with nothing recorded - where a difference
usually comes from. Agreeing books post nothing and are marked reconciled; a
difference is posted on the day as *Unaccounted*, which a batch **Categorize**
files elsewhere once you know what it was ([Reconciliation](/austeris/reference/ledger/#reconciliation)).

**Reconciliations** lists each one: what the bank showed, what was posted -
opening the entry - and whether the books of that day have moved since. Taking
one back takes its entry to the trash with it.

## Entries

Every movement of money, newest first, with who was paid, where, the tags, and
what it did to each account.

### One line

The field at the top takes the same line as `austeris add`, read by the same
parser on the server. On a list narrowed to one account, a line that names no
account is recorded against that one:

```text
45000 food lunch @casarica #trip from cash
```

`from` names the account, `@` who was paid, `#` a tag, a currency code and
`@rate` an amount in another currency, and a leading `~` marks it held. What
the line created - a counterparty, a tag - is said when it is recorded, so a
typo is seen at once. A line that says nothing it was for - `45000` at the till
- is recorded as a **draft**, marked *Unsorted*, and sorted later. See [the ledger reference](/austeris/reference/ledger/)
for the whole grammar.

### New entry

An expense or an income split across categories, or a transfer between two of
your accounts in one currency.

The account's side is never typed: it is the sum of the split, worked out
exactly, so the entry balances by construction. A category or a counterparty
that does not exist yet is typed into its field and created when the entry is
saved - a cancelled form leaves nothing behind. A counterparty with a usual
category fills it in. A part left without a category is money to sort later:
the entry is recorded as a draft. **Held** records a card payment the bank has
not posted.

Money in another currency than the account's is the one line's job, or an
exchange's.

### Exchange

What left one account and what arrived in another, both as the receipt says
them. The form shows the day's official rate while you type; once recorded, it
says the rate the deal was done at, the reference it is measured against, and
what the difference cost - on a line of its own, under the exchange fees
category.

**Read the slip** - once both accounts are chosen - takes a photo of the
exchange office's slip, on a phone with the camera. The installation reads it
([Imports](/austeris/reference/imports/#post-apiv1importsslips)) and fills in the
amounts it found, working one out from the slip's rate when only the other was
legible; what was read is shown beside the fields, with the text itself, to
check before recording. The photo is kept with the exchange once it is
recorded - also when nothing on it could be read.

### An entry

Opening an entry shows every line of it, the files kept with it and its
history. From there its description, day, counterparty, tags and place can be
changed; its lines cannot - an amount that was wrong is an entry deleted and
recorded again, which keeps every balance it ever produced explainable.

**Files** are what proves the entry: **Attach a file** takes a photo - on a
phone the camera is offered - a PDF or a receipt's XML, ten megabytes each at
most. A picture shows as a thumbnail, and every file opens in a tab of its own.
The cross beside one takes it off, to the trash, with **Undo** on the note that
says so.

**History** lists what happened to the entry, oldest first: who recorded it -
you, a module, or something that wrote to the database outside austeris - and
every change after, with what it was before and what it became: the old day and
the new, the tags put on and taken off, the amount a hold was posted for, the
files attached and removed.

**Delete** sends the entry to the trash with its files, and the note that says
so carries **Undo**. A draft has **Sort**, which gives its unsorted money a
category.

**Record again today** copies it onto today; a payment in another currency is
converted again at today's rate, and an exchange is not offered. **Make a
button** turns a payment from one account on one category into a
[button](#record).

A held entry is **posted** with the day the bank posted it, and, when the bank
took another amount than was held - a hotel's pre-authorisation, a charge in
another currency at the bank's rate - with that amount. A split cannot post for
another amount: there is no saying which of its parts changed.

### Drafts and sorting many at once

How many drafts wait is beside **Entries** in the navigation, and the
**Unsorted** filter lists them. A box at the start of each row chooses it - the
one at the top chooses every entry shown - and the bar under the list does to
all of them at once what it says:

- **Categorize** gives them one category: their unsorted money, and money on
  your own categories. Fees an exchange or a trade took stay where they are.
- **Move** moves their money to another account in the same currency - entries
  recorded against the wrong one. It is offered when they agree on an account:
  the one the list is narrowed to, or the one every chosen entry moves.
- **Tag** puts labels on and takes them off.

What could not be changed - a transfer has no category to give - is said on the
note, with how many were.

A list narrowed to one counterparty offers **Merge**: the counterparty's entries
and buttons go to the one chosen, which takes its usual category when it has
none, and typing the merged name - `@supersies` - finds the one it was merged
into from then on.

### The keyboard

**?** opens the sheet of every key the screen answers to. On the entries,
**J** and **K** (or the arrows) walk a cursor down and up the list, **Enter**
opens the entry under it, **X** chooses it, and **C**, **M** and **T**
categorize, move or tag the chosen entries - or the one under the cursor when
none is chosen. **Escape** lets the choice go, **N** starts a new entry and
**/** goes to the one line. **G** and a letter goes to a screen: **G R**
record, **G A** accounts, **G E** entries, **G P** portfolio, **G I** import.
Letters wait while you type in a field.

### The trash

Behind the bin beside **Exchange**: the entries deleted, the files taken off
entries and - with the portfolio on - the trades deleted, each with the day it
is erased for good - thirty days after it went in. **Restore** puts it back as
it was: an entry under its own id, with its lines, its files and its history; a
file on its entry; a trade with its money booked again. **Erase** and **Empty the
trash** are asked about first, because nothing brings back what they erase.

### Filters

A period, an account, a category, a tag, a counterparty, whether the bank
has posted it, and - while there are any - the drafts. The filter is in the address, so a filtered list can be
bookmarked, reloaded or sent to the next tab.

## Portfolio

What you hold at brokers and on exchanges, and what it is worth
([Portfolio](/austeris/reference/portfolio/)), shown while the installation runs
the module. Five parts:

- **Holdings** - each brokerage and crypto wallet account: its money first,
  then every position, with its price and value in one currency, and what the
  account and everything add up to. The currency is remembered in this browser;
  until you choose, it is the one most of your accounts are in. What has no
  price is named under the total and left out of it; a price older than it
  stays current for is marked `*`, and says when it is from. Beside a
  position's value, what it has gained and not sold - with its sign, a loss
  below nothing - over what its lots cost; under the total, the gain of all of
  them.
- **Trades** - every trade, the latest first, with what it moved the account's
  money by. **Record a trade** opens the form: buy, sell, transfer or receive,
  the account, the instrument, how many, the price per unit in the account's
  currency, the fee and when - and, before it is saved, what the money on the
  account will move by. A transfer's fee is in units of what was sent. A
  receive - a staking reward, an airdrop, a gift - has no fee, and its worth per
  unit when it arrived may be left empty for the market's price of that moment.
  Opened, a trade is changed or deleted in the same form, its numbers written as
  your language writes them, with its history under it; its money moves with it.
- **Gains** - a year's sales: what each brought in less its fee, what the lots
  it took cost, and the gain, in the currency the holdings are read in; then how
  each account counts which lots a sale takes - first in first out, last in
  first out, or the average cost - which you can change, every gain on the
  account counted again; and the lots still held, each with when it was
  acquired and what it cost.
- **Instruments** - what can be priced, with its latest price and how old it is.
  **Price it** records a price by hand; **Add an instrument** adds a coin, a
  share, a fund, or something priced by hand only.
- **Snapshots** - **Take a snapshot** keeps what the portfolio holds and is worth
  today, or held on a day past. Opened, a snapshot is set beside now - or
  beside another snapshot - line by line: how many then and now, what they were
  worth, and the change.

A trade's money is on the Entries screen like any entry, with a **Holdings**
line beside the account's and its fee under **Trading fees**. It says it is kept by the portfolio: it is not
deleted, repeated or moved to another day there, and its tags, counterparty and
place are still yours.

## Import

Receipts read into the books ([Imports](/austeris/reference/imports/)), shown
while the installation runs the module. **Add receipts** takes a receipt's XML
file - several at once - and says what they came to; **Paid from** names the
account for receipts that do not say, as a card payment does not say which
card.

**Waiting** lists the receipts that are not in the books yet, each with what it
waits for: which account paid, what it was for, or why the books did not take
it. Choose them and **Book**; a category typed that does not exist yet is
created, and the shop takes it as its usual one. **Recent** lists what went in
and what could not be read, and why. **Dismiss** takes a document off the list;
an entry it became stays.

Receipts dropped in the installation's folder arrive here too, marked *from the
folder*.

## Language, numbers and themes

English and Russian. The first visit follows the browser's languages; a choice
made on the sign-in screen or in the menu is remembered in this browser. Dates
and numbers are written the way the interface's language writes them -
`₲1,250,000` in English, `1 250 000 ₲` in Russian - with each currency's own
digits: guaraníes have no minor unit, dollars and roubles have two, a coin keeps
every digit it has.

The theme follows the operating system: dark or light, with nothing to set.

On a phone the screens are the same, the navigation moves to the bottom, the
filters open as a sheet, and what a table has no room for - what is available,
the total's currency - moves under the amount it belongs to. Every field is at
least sixteen pixels high in type, so a phone does not zoom the page into it.

An amount is read the way the interface's language writes one, and the
currency's own digits settle the rest: guaraníes have none, so `231.500` is two
hundred thirty-one thousand in any language, as it is in a typed line.
