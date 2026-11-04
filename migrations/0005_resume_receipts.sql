-- A resumed secret-bearing save needs its own durable retry receipt, even after
-- the interface's pending_operation pointer has been cleared.
CREATE TABLE operation_resumes (
 actor_uuid text NOT NULL,
 key text NOT NULL,
 target_id text NOT NULL,
 operation_id uuid NOT NULL REFERENCES operations(id) ON DELETE CASCADE,
 created_at timestamptz NOT NULL DEFAULT now(),
 PRIMARY KEY(actor_uuid,key)
);
