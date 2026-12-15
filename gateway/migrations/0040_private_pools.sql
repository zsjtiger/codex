-- Existing pools keep their node-local volumes.
ALTER TABLE environments ADD COLUMN private_sandboxes boolean NOT NULL DEFAULT false;
