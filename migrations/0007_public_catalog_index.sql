-- Keep the anonymous catalog on a bounded published-only index in display order.
CREATE INDEX interfaces_public_catalog_order
 ON interfaces (updated_at DESC, interface_id ASC)
 WHERE state->>'published' = 'true';
