-- The previous schema keeps no reconciliations. Rolling back over one would
-- forget a balance the person read off their bank, so it is refused rather
-- than done quietly; the entries that brought the books in line are ordinary
-- entries and would stay.
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM reconciliations) THEN
        RAISE EXCEPTION 'accounts have been reconciled, which the previous schema cannot keep; delete the reconciliations before rolling back';
    END IF;
END;
$$;

DROP TABLE reconciliations;

-- The category money the books missed was filed under stays, with what is in
-- it, as one of the person's own. A value cannot leave an enum: the word stays
-- in the type, unused.
UPDATE categories SET purpose = NULL WHERE purpose::text = 'unaccounted';
