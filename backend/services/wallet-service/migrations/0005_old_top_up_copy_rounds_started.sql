ALTER TABLE old_top_up_copy
    ADD COLUMN rounds_started bigint NOT NULL DEFAULT 0,
    ADD COLUMN opened_again_in_round bigint;
