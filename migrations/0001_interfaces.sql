CREATE TABLE interfaces (
 interface_id text PRIMARY KEY,
 state jsonb NOT NULL,
 revision bigint NOT NULL,
 pending_operation uuid,
 created_at timestamptz NOT NULL DEFAULT now(),
 updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX interfaces_published ON interfaces ((state->>'published'));
CREATE TABLE operations (
 id uuid PRIMARY KEY,
 actor_uuid text NOT NULL,
 key text NOT NULL,
 request_hash text NOT NULL,
 target_id text NOT NULL,
 proposed_state jsonb NOT NULL,
 response_cipher text,
 created_at timestamptz NOT NULL DEFAULT now(),
 UNIQUE(actor_uuid,key)
);
CREATE TABLE invitations (
 id uuid PRIMARY KEY,
 interface_id text NOT NULL REFERENCES interfaces(interface_id),
 inviter_uuid text NOT NULL,
 target_uuid text NOT NULL,
 target jsonb NOT NULL,
 status text NOT NULL DEFAULT 'pending',
 created_at timestamptz NOT NULL DEFAULT now(),
 UNIQUE(interface_id,target_uuid)
);
CREATE TABLE events (
 id bigserial PRIMARY KEY,
 interface_id text NOT NULL REFERENCES interfaces(interface_id),
 actor_uuid text NOT NULL,
 action text NOT NULL,
 detail jsonb NOT NULL,
 created_at timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE uploads (
 id uuid PRIMARY KEY,
 interface_id text NOT NULL REFERENCES interfaces(interface_id),
 filename text NOT NULL,
 content_type text NOT NULL,
 category text NOT NULL,
 size bigint NOT NULL,
 sha256 text NOT NULL,
 path text NOT NULL,
 created_at timestamptz NOT NULL DEFAULT now()
);
