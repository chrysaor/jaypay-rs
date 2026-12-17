ALTER TABLE old_top_up_copy
    ADD COLUMN revision bigint NOT NULL DEFAULT 0,
    ADD COLUMN retirement_id uuid,
    ADD COLUMN certified_at timestamptz,
    ADD COLUMN final_comparison_id bigint REFERENCES handover_comparison (comparison_id),
    ADD CONSTRAINT old_top_up_copy_certified_whole CHECK (
        (retirement_id IS NULL) = (certified_at IS NULL)
        AND (certified_at IS NULL) = (final_comparison_id IS NULL)
    );
