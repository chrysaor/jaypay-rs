ALTER TABLE old_top_up_copy
    ADD COLUMN drain_version integer,
    ADD COLUMN drain_version_finished_at timestamptz;

ALTER TABLE handover_difference
    DROP CONSTRAINT handover_difference_kind_check,
    ADD CONSTRAINT handover_difference_kind_check CHECK (kind IN (
        'ONLY_ON_THE_LEDGER', 'ONLY_IN_WALLET_SERVICE', 'TOP_UP_DIFFERS', 'RUN_BY_BOTH',
        'OLD_TOP_UP_NOT_COPIED', 'OLD_TOP_UP_DIFFERS', 'COPIED_NOT_IN_MONEY_SERVICE'
    ));
