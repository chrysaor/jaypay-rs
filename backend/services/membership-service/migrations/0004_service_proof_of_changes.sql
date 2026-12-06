ALTER TABLE membership_change ADD COLUMN service_proof text;

ALTER TABLE membership_change ADD CONSTRAINT membership_change_says_how_the_service_was_known CHECK (
    service_proof IS NULL OR (changed_by = 'SYSTEM' AND service_proof IN ('PROVEN', 'DECLARED', 'SELF'))
);
