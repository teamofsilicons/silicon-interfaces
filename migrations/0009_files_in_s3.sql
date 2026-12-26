-- Files are in S3. This is the name of the object that holds the file; `path` is where older files
-- were on the server's own disk, and is empty for newer ones.
ALTER TABLE uploads ADD COLUMN object text;
CREATE UNIQUE INDEX uploads_object ON uploads(object) WHERE object IS NOT NULL;
-- An upload shows that it still runs, so that the slot of a stopped server is free again soon.
ALTER TABLE upload_reservations ADD COLUMN alive_until timestamptz;
-- The one server that cleans up after an upload has until then. An upload that is being cleaned up
-- can't be finished any more.
ALTER TABLE upload_reservations ADD COLUMN cleaning_until timestamptz;
