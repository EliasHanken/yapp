-- How many times building an export was started. One that ends the server each time (it
-- ran out of memory, say) would otherwise be started again at every start, for good.
ALTER TABLE account_exports ADD COLUMN attempts smallint NOT NULL DEFAULT 0;
