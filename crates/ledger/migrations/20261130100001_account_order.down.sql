-- The previous schema lists accounts by kind and name; the order a person
-- chose is forgotten.
DROP TRIGGER accounts_go_last ON accounts;
DROP FUNCTION accounts_go_last();
ALTER TABLE accounts DROP COLUMN position;
