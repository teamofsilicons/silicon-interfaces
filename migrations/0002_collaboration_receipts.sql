CREATE TABLE collaboration_receipts (
 actor_uuid text NOT NULL,
 key text NOT NULL,
 request_hash text NOT NULL,
 response jsonb NOT NULL,
 created_at timestamptz NOT NULL DEFAULT now(),
 PRIMARY KEY (actor_uuid, key)
);
