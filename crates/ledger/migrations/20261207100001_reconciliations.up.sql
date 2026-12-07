-- What the bank said an account held, and the books brought in line with it.
--
-- A reconciliation is something the person saw: on this day, this account
-- held this much - the statement's balance, the number in the bank's app, the
-- notes counted out of the wallet. It is kept as that, beside the books rather
-- than in them: the books' balance is the sum of their lines and is never
-- stored (ADR 0007), and what a person read off a screen is a second fact
-- about the account, not a copy of the first.
--
-- When the two disagree, the difference is posted as an ordinary entry the
-- same day - money that left or arrived without a record - and the
-- reconciliation remembers which entry that was. Whether the account is still
-- reconciled is read, not kept: the books' balance at the end of the day,
-- against what the person read. An entry recorded late for that week, or one
-- deleted, shows as the books having moved since (ADR 0021).

-- Money the books missed, found by reconciling: the ledger files the
-- difference under a category of its own, found by purpose like the exchange
-- fees, so the person may rename it or move it.
ALTER TYPE category_purpose ADD VALUE IF NOT EXISTS 'unaccounted';

CREATE TABLE reconciliations (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    owner_id    uuid        NOT NULL,
    account_id  uuid        NOT NULL,
    -- The day the balance was read, as the books keep days: the balance is the
    -- account's at the end of it.
    on_date     date        NOT NULL,
    -- What the person read: the account's posted balance, in its currency.
    balance     numeric(38, 18) NOT NULL,
    -- What the books were off by when it was read, and was posted to bring
    -- them in line: `balance` less the books' balance then. Zero when they
    -- agreed. What happened, kept as it happened - the books may move since,
    -- and this does not.
    difference  numeric(38, 18) NOT NULL,
    -- The entry that posted the difference. Not a foreign key, as an
    -- attachment's entry is not: an entry in the trash is not in `entries`, and
    -- restoring it brings it back under the same id. Absent when there was no
    -- difference to post.
    entry_id    uuid,
    created_at  timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT reconciliations_posted_what_differed CHECK ((difference = 0) = (entry_id IS NULL)),
    -- An account goes with its reconciliations; accounts are closed rather
    -- than deleted, so this is a person's books being erased as a whole.
    CONSTRAINT reconciliations_account_fkey FOREIGN KEY (owner_id, account_id) REFERENCES accounts (owner_id, id) ON DELETE CASCADE
);

-- An account's latest reconciliation is read with every balance.
CREATE INDEX reconciliations_account_idx ON reconciliations (account_id, on_date DESC, created_at DESC);
CREATE INDEX reconciliations_owner_idx ON reconciliations (owner_id);
