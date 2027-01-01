SET LOCAL lock_timeout = '5s';

DO $$
DECLARE
    left_by_the_old_sender text;
BEGIN
    IF EXISTS (SELECT FROM public.refund_line_authority WHERE mode <> 'LEDGER') THEN
        RAISE EXCEPTION 'REFUND_LINE_NOT_TURNED: this database was not turned to refunds whose side the ledger decides. Nothing was changed. Run payment-service 0.21.0 beside money-service 0.21.0 on it, then 0.22.0 and 0.23.0, see https://github.com/chrysaor/jaypay-rs/blob/v0.21.0/docs/runbooks/refund-line-by-ledger.md';
    END IF;
    IF EXISTS (SELECT FROM public.payout_authority WHERE state = 'CUTOVER') THEN
        RAISE EXCEPTION 'HANDOVER_NOT_ENDED: the handover of the stops of the payouts to money-service was not ended in this database. Nothing was changed. Run payment-service 0.21.0 beside money-service 0.21.0 on it, then 0.22.0 and 0.23.0, see https://github.com/chrysaor/jaypay-rs/blob/v0.21.0/docs/runbooks/payout-authority-cutover.md';
    END IF;
    IF EXISTS (SELECT FROM public.payout_authority WHERE state = 'LEGACY')
       AND (EXISTS (SELECT FROM public.payout_stop)
            OR EXISTS (SELECT FROM public.payout_effect_permit)
            OR EXISTS (SELECT FROM public.payout_authority_change)
            OR EXISTS (SELECT FROM public.payout)) THEN
        RAISE EXCEPTION 'NOT_HANDED_OVER: the stops of the payouts in this database were not handed over to money-service. Nothing was changed. Run payment-service 0.21.0 beside money-service 0.21.0 on it, then 0.22.0 and 0.23.0, see https://github.com/chrysaor/jaypay-rs/blob/v0.21.0/docs/runbooks/payout-authority-cutover.md';
    END IF;

    SELECT string_agg(found.rows || ' ' || found.code, ', ' ORDER BY found.place)
      INTO left_by_the_old_sender
      FROM (VALUES
        (1, 'OLD_PAYOUT_OPEN',
         (SELECT count(*) FROM public.payout
           WHERE payout_status IN ('UNCONFIRMED', 'PROCESSING', 'NEEDS_REVIEW'))),
        (2, 'OLD_PAYOUT_CLOSED_WITHOUT_THE_BANK',
         (SELECT count(*) FROM public.payout
           WHERE payout_status = 'CLOSED_AS_NOT_PAID' AND closed_without_the_bank
             AND bank_answered_after_close_at IS NULL)),
        (3, 'OLD_PAYOUT_NOT_ACKNOWLEDGED',
         (SELECT count(*) FROM public.payout
           WHERE payout_status IN ('CLOSED_BUT_PAID', 'PAID_DESPITE_REFUSAL')
             AND acknowledged_at IS NULL)),
        (4, 'OLD_PAYOUT_CLAIM_NOT_BOOKED',
         (SELECT count(*) FROM public.payout
            JOIN public.payout_payment ON payout_payment.payout_id = payout.payout_id
           WHERE payout.payout_status = 'CLOSED_BUT_PAID' AND payout.claim_booked_at IS NULL
             AND EXISTS (SELECT FROM public.payout_payment other
                           JOIN public.payout landed ON landed.payout_id = other.payout_id
                          WHERE other.payment_id = payout_payment.payment_id
                            AND landed.payout_id <> payout.payout_id
                            AND (landed.payout_status IN ('PAID', 'PAID_DESPITE_REFUSAL', 'CLOSED_AS_PAID')
                                 OR (landed.payout_status = 'CLOSED_BUT_PAID'
                                     AND landed.payout_id < payout.payout_id))))),
        (5, 'OLD_PAYOUT_NOT_OF_ONE_PAYMENT',
         (SELECT count(*) FROM public.payout
           WHERE (SELECT count(*) FROM public.payout_payment
                   WHERE payout_payment.payout_id = payout.payout_id) <> 1)),
        (6, 'OLD_PAYOUT_WITHOUT_A_PUBLIC_ID',
         (SELECT count(*) FROM public.payout WHERE public_id IS NULL)),
        (7, 'OLD_PAYOUT_HANDOVER_NOT_ENDED',
         (SELECT count(*) FROM public.old_payout_handover WHERE handed_over_at IS NULL)),
        (8, 'OLD_PAYOUT_CHANGED_SINCE_IT_WAS_KEPT',
         (SELECT count(*) FROM public.payout
           WHERE NOT EXISTS (SELECT FROM public.old_payout kept
                              WHERE kept.payout_id = payout.payout_id
                                AND (kept.payout_status, kept.answered_at, kept.refusal_code,
                                     kept.refusal_message, kept.acknowledged_at,
                                     kept.closed_without_the_bank, kept.bank_answered_after_close_at,
                                     kept.claim_booked_at)
                                    IS NOT DISTINCT FROM
                                    (payout.payout_status::text, payout.answered_at, payout.refusal_code,
                                     payout.refusal_message, payout.acknowledged_at,
                                     payout.closed_without_the_bank, payout.bank_answered_after_close_at,
                                     payout.claim_booked_at)))),
        (9, 'OLD_PAYOUT_HANDOVER_WITHOUT_ITS_MARK',
         (SELECT count(*) FROM (SELECT DISTINCT payment_id FROM public.old_payout) tried
           WHERE EXISTS (SELECT FROM public.old_payout_handover taken
                          WHERE taken.payment_id = tried.payment_id
                            AND taken.handed_over_at IS NOT NULL)
                 <> EXISTS (SELECT FROM public.payout_preparation marked
                             WHERE marked.payment_id = tried.payment_id
                               AND marked.batch_source = 'HANDOVER')))
      ) AS found (place, code, rows)
     WHERE found.rows > 0;
    IF left_by_the_old_sender IS NOT NULL THEN
        RAISE EXCEPTION 'OLD_PAYOUTS_NOT_ENDED: this database holds work of the sender of 0.22.0 that is not ended. Nothing was changed. Left: %, see docs/runbooks/old-payouts-before-0-23-0.md', left_by_the_old_sender;
    END IF;
END;
$$;
