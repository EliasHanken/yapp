-- A ban ends what somebody made that works without signing in, in that community. Once, for the bans
-- there are: the same, with the same marks. Nobody did it, so the log names nobody.
-- From the bans to what they're about, each by an index. Run again, it finds nothing.
WITH gone AS (
    DELETE FROM bot_tokens t USING workspace_bans b, app_installations i
    WHERE t.made_by = b.user_id AND i.id = t.installation_id AND i.workspace_id = b.workspace_id
    RETURNING i.id, i.workspace_id, i.bot_id
), unlinked AS (
    DELETE FROM app_linked_computers l USING gone WHERE l.installation_id = gone.id
)
INSERT INTO audit_log (workspace_id, action, target_user_id, detail)
SELECT gone.workspace_id, 'app_token_ended', gone.bot_id, u.display_name
FROM gone JOIN users u ON u.id = gone.bot_id;

-- Codes nobody used yet, for the apps the server made for them.
DELETE FROM app_link_codes c USING app_installations i, apps a, workspace_bans b
WHERE i.id = c.installation_id AND a.id = i.app_id AND a.made
    AND b.workspace_id = i.workspace_id AND b.user_id = a.developer_id;

WITH ended AS (
    UPDATE webhooks w SET token_hash = NULL FROM workspace_bans b
    WHERE w.secrets_holder = b.user_id AND w.workspace_id = b.workspace_id
        AND w.token_hash IS NOT NULL
    RETURNING w.workspace_id, w.bot_id, w.channel_id
)
INSERT INTO audit_log (workspace_id, action, target_user_id, detail, channel_id)
SELECT ended.workspace_id, 'webhook_ended', ended.bot_id, u.display_name || ' in #' || c.name,
    ended.channel_id
FROM ended JOIN users u ON u.id = ended.bot_id JOIN channels c ON c.id = ended.channel_id;
