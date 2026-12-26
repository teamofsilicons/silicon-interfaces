-- One server at a time tells Accounts that a new secret is saved. It has until then.
ALTER TABLE operations ADD COLUMN ack_claimed_until timestamptz;
CREATE INDEX operations_unacknowledged ON operations(created_at)
 WHERE response_cipher IS NOT NULL AND NOT accounts_acknowledged;
-- How many requests each visitor made in the current minute, over all servers. Losing it does no
-- harm, so it is unlogged.
CREATE UNLOGGED TABLE rate_limits (
 client text PRIMARY KEY,
 started_at timestamptz NOT NULL,
 count integer NOT NULL
);
