ALTER TABLE operations ADD COLUMN action text NOT NULL DEFAULT '';
ALTER TABLE operations ADD COLUMN is_creation boolean NOT NULL DEFAULT false;
ALTER TABLE operations ADD COLUMN rotates_secret boolean NOT NULL DEFAULT false;
