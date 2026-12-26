-- What somebody works on: by creator, by owning organization, and by co-author.
CREATE INDEX interfaces_creators ON interfaces USING gin ((state->'creators') jsonb_path_ops);
CREATE INDEX interfaces_organization ON interfaces ((state->>'organization_id'));
CREATE INDEX interfaces_authors ON interfaces USING gin ((state->'author_organizations'));
-- Who invited whom.
CREATE INDEX events_invited_by ON events (actor_uuid) WHERE action='creator_invited';
CREATE INDEX events_invited ON events ((detail->>'target_uuid')) WHERE action='creator_invited';
CREATE INDEX invitations_target ON invitations (target_uuid,created_at DESC);
