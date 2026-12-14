-- Calls in direct messages and groups (M2a slice 8, ADR-0013). When a conversation's
-- call ends, the server writes one message for it, authored by whoever started the
-- call; `call` holds its record (start, end, whether anyone answered) as the protocol's
-- CallRecordDto. Only the server sets it: such a message can't be sent, edited or
-- deleted, and search skips it. A call going on is not stored: it lives in the gateway.
ALTER TABLE messages ADD COLUMN call jsonb;
