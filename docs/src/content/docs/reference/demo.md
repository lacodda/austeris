---
title: Demo
description: A made-up household, for a first look and for screenshots.
---

The demo fills an empty installation with a household that does not exist, so
there is something to look at before anything real is typed - and so
screenshots never carry a real number.

## Two ways to ask for it

On an installation running every service in one process (the default), set
the flag and start:

```ini
AUSTERIS_DEMO=true
```

With a container per service no one process holds every schema, so the flag is
refused there, and the demo is a one-off command on an empty database instead:

```console
$ docker compose --profile split run --rm identity demo
$ docker compose --profile split up -d
```

Either way it prints how to sign in:

```text
  A demo household was created. Everything in it is made up.

      email:    demo@austeris.local
      password: austeris-demo
```

## What is in it

- **Accounts:** `Everyday` (bank, EUR), `Cash` (EUR), `Savings` (deposit, EUR)
  and `Travel card` (card, USD) - and, to invest from, `Broker` (brokerage,
  EUR), `Coin exchange` (crypto wallet, kept in the stablecoin USDT) and
  `Cold wallet` (crypto wallet).
- **Categories:** `Salary` and `Side work` coming in; `Home` (`Rent`,
  `Utilities`), `Food` (`Groceries`, `Eating out`), `Transport`, `Health`,
  `Fun` and `Trips` going out.
- **Four months of entries** up to today: a salary on the first, rent on the
  third, groceries every few days, weekly trips to the cash machine and a
  monthly transfer into savings - transfers are entries like any other.
- **The shops and people it pays**, each with its usual category: the grocer,
  the bistro, the landlord, the power company, the employer and a few more.
- **A trip every other month**, paid from the dollar card in Boston, with the
  dollars bought before it - all of it tagged `trip-YYYY-MM`, so a tag's
  totals have something to gather.
- **Held card payments** for the last two days, which the next run posts once a
  bank would have.
- **A dollar rate for every day**, so balances in two currencies add up.
- **Something to remember:** the latest groceries keep a made-up receipt as a
  PDF and have their description put right, and the same payment typed a second
  time is deleted - so the files, the history and the trash are not empty. Made
  once: a run that finds any of it, or anything a person deleted or changed,
  leaves it be.
- **Two instruments nobody trades**, `DMC` and `DWLD`, with a price a day - and
  the coin's price this hour, so it is current when the demo has just started.
  Their names are invented on purpose: a demo price can never be mistaken for a
  real one.
- **Sixteen trades**, recorded through the portfolio itself so their money is
  booked as any trade's is: the index fund bought every fortnight on the
  broker, the coin bought monthly on the exchange, a little more of it received
  as a staking reward, some of it sold - so there is a gain to see - and some
  sent on to the cold wallet. A USDT rate for every day values the exchange's
  money, and a snapshot six weeks in gives *now* something to be compared with.

- **Two payments to sort** - cash nobody wrote down, and a card payment to a
  shop whose name says nothing - under Entries, Unsorted.
- **A look at the bank six days ago:** the everyday account agreed with it, and
  the wallet was 3.40 short, which is in the books as money unaccounted for.
- **A payday** on the first of next month, with two bills before it, and a last
  visit a week ago - so the overview says what is free to spend each day, and
  what changed since.
- **Two receipts read in** from a trip to Asuncion: one paid by the travel card
  and held until the bank says what it took, one paid in cash and waiting to be
  told from which account.

Every screen of the web interface has something on it. What the demo writes is
marked with the source `demo`, and the entry of the receipt with `imports`, as
any receipt's is.

## What it will not do

- **Share an installation with real people.** If anyone but the demo household
  has an account, it refuses and says so. The prices it writes are shared by
  everyone on an installation, and made-up prices must never reach real books.
  Start from an empty database to see it.
- **Duplicate anything.** Each day's entries carry a key made from the day, and
  accounts and categories are found by name before they are created; each of
  the sixteen trades is recorded under a key of its own, so it is recorded once
  on the day the demo first ran and never again. Running it again - or
  restarting with the flag still set - adds the days since the last run and
  nothing else.
