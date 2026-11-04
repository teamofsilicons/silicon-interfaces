-- Reserve storage and one upload slot before receiving bytes. Reservations live
-- through crashes until a sweeper removes abandoned files after their deadline.
CREATE TABLE upload_reservations (
 id uuid PRIMARY KEY,
 upload_id uuid NOT NULL,
 active boolean NOT NULL DEFAULT true,
 reserved_bytes bigint NOT NULL CHECK (reserved_bytes > 0),
 expires_at timestamptz NOT NULL,
 created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX upload_reservations_expiry ON upload_reservations(expires_at);
