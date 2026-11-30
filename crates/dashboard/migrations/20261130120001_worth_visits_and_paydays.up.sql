-- The people this service keeps a history for, and the currency each reads
-- their money in. A person is here from the first time they open the
-- dashboard; their history is then worked out back to the start of their
-- books, so nothing is lost by arriving late.
CREATE TABLE people (
    owner_id   uuid PRIMARY KEY,
    -- Every total of theirs is added up in it.
    currency   text        NOT NULL,
    -- Whether they chose it, or it is the one most of their accounts were in
    -- when they first came.
    chosen     bool        NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);

-- What a person had at the end of a day, all of it, in their currency.
--
-- Today's row is taken again every hour, and so are the days of the week
-- before it, which late entries still change; older days are kept as they
-- were taken.
CREATE TABLE worth_days (
    owner_id    uuid           NOT NULL REFERENCES people (owner_id) ON DELETE CASCADE,
    on_date     date           NOT NULL,
    currency    text           NOT NULL,
    -- What every account worth more than nothing was worth: its money and
    -- the positions on it.
    assets      numeric(38, 18) NOT NULL CHECK (assets >= 0),
    -- What every account worth less than nothing owed, as a positive amount.
    liabilities numeric(38, 18) NOT NULL CHECK (liabilities >= 0),
    -- What is not in either for want of a rate or a price - a currency, a
    -- ticker, or a module that did not answer.
    left_out    text[]         NOT NULL DEFAULT '{}',
    taken_at    timestamptz    NOT NULL DEFAULT now(),
    PRIMARY KEY (owner_id, on_date)
);

-- The days a person opened the dashboard: "since you were last here" is since
-- the latest of them before today.
CREATE TABLE visits (
    owner_id uuid NOT NULL REFERENCES people (owner_id) ON DELETE CASCADE,
    on_date  date NOT NULL,
    PRIMARY KEY (owner_id, on_date)
);

-- When a person is next paid, said by hand until regular income knows it.
CREATE TABLE paydays (
    owner_id   uuid           PRIMARY KEY REFERENCES people (owner_id) ON DELETE CASCADE,
    on_date    date           NOT NULL,
    -- What is expected to arrive; absent when not said.
    amount     numeric(38, 18) CHECK (amount > 0),
    currency   text,
    updated_at timestamptz    NOT NULL DEFAULT now(),
    CHECK ((amount IS NULL) = (currency IS NULL))
);

-- What has to be paid before then: the obligations a day's free money is
-- worked out after.
CREATE TABLE bills (
    id         uuid           PRIMARY KEY DEFAULT gen_random_uuid(),
    owner_id   uuid           NOT NULL REFERENCES people (owner_id) ON DELETE CASCADE,
    name       text           NOT NULL CHECK (btrim(name) <> ''),
    amount     numeric(38, 18) NOT NULL CHECK (amount > 0),
    currency   text           NOT NULL,
    due_on     date           NOT NULL,
    created_at timestamptz    NOT NULL DEFAULT now()
);

CREATE INDEX bills_owner_due_idx ON bills (owner_id, due_on);
