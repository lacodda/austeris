-- The order a person keeps their accounts in. One number per account: the
-- list reads in it, and the groups of accounts - one per kind - stand in the
-- order of their first account, so moving a whole group is moving its
-- accounts. A second number for the groups would be a second order that could
-- disagree with the first.
ALTER TABLE accounts ADD COLUMN position integer;

-- The order the list had until now: by kind, then by name.
UPDATE accounts a
   SET position = o.position
  FROM (SELECT id, row_number() OVER (PARTITION BY owner_id ORDER BY kind, lower(name), id) - 1 AS position FROM accounts) o
 WHERE o.id = a.id;

-- A new account goes last, whoever inserts it: the API, the demo, an import.
CREATE FUNCTION accounts_go_last() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.position IS NULL THEN
        SELECT COALESCE(max(position) + 1, 0) INTO NEW.position FROM accounts WHERE owner_id = NEW.owner_id;
    END IF;
    RETURN NEW;
END
$$;

CREATE TRIGGER accounts_go_last BEFORE INSERT ON accounts FOR EACH ROW EXECUTE FUNCTION accounts_go_last();

ALTER TABLE accounts ALTER COLUMN position SET NOT NULL;
