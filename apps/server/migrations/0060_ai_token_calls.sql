-- Recent use of personal AI tokens: one row per MCP tool call (ADR-0020 §6, Connect
-- slice 7, docs/plans/2026-12-20-connect.md part 3). The token's owner alone sees it.
-- Rows are kept 7 days (and after the token is revoked), and go with the token, which
-- goes with the account.
--
-- The daily caps are counted from here, so a restart doesn't reset them: 600 calls a
-- token, 2,000 messages returned a person in a workspace. A call is written before it
-- runs, holding as many messages as it may return, and settled to what it returned.
CREATE TABLE access_token_calls (
    id            uuid PRIMARY KEY,
    token_id      uuid NOT NULL REFERENCES access_tokens (id) ON DELETE CASCADE,
    tool          text NOT NULL CHECK (tool IN ('about', 'list_channels', 'search_messages',
                      'read_channel', 'read_thread', 'list_members')),
    -- The channel the call read, only once the reach check let it through.
    channel_id    uuid REFERENCES channels (id) ON DELETE SET NULL,
    -- Messages (or channels, or members) it returned; while it runs, what it may return.
    result_count  integer NOT NULL CHECK (result_count >= 0),
    -- The search words as used, after the query's cleaning: never the raw input.
    search        text CHECK (char_length(search) <= 200),
    -- Whether it answered: false while it runs, and for a call refused or failed.
    ok            boolean NOT NULL DEFAULT false,
    at            timestamptz NOT NULL DEFAULT now()
);
-- A token's recent use and its daily count; the 7-day sweep.
CREATE INDEX access_token_calls_by_token ON access_token_calls (token_id, at);
CREATE INDEX access_token_calls_at ON access_token_calls (at);
-- A person's tokens in a workspace, ended ones too: the daily message cap counts them
-- all, so revoking and making a new token doesn't reset it.
CREATE INDEX access_tokens_by_user_workspace ON access_tokens (user_id, workspace_id);
