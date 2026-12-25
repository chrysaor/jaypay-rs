SET LOCAL lock_timeout = '5s';

SELECT closed_at FROM top_up_admission FOR UPDATE;

WITH closed AS (
    UPDATE top_up_admission
    SET closed_at = now(),
        closed_by = 'money-service'
    WHERE closed_at IS NULL
      AND NOT EXISTS (SELECT 1 FROM top_up_retirement)
      AND NOT EXISTS (
          SELECT 1 FROM wallet_change change
          WHERE change.change_type = 'INCREASE'
            AND change.refunded_request_id IS NULL
            AND (
                change.request_id NOT LIKE 'remittance-%'
                OR change.status NOT IN ('SUCCEEDED', 'FAILED', 'VOIDED')
                OR change.request_id IN (
                    SELECT line.account_owner
                    FROM ledger_line line
                    WHERE line.account_type = 'RECHARGE_SUSPENSE'
                    GROUP BY line.account_owner
                    HAVING sum(line.amount) <> 0
                )
            )
            AND NOT EXISTS (
                SELECT 1 FROM ledger_top_up_opened opened
                WHERE opened.request_id = change.request_id
            )
      )
      AND NOT EXISTS (SELECT 1 FROM outlast_saga saga WHERE saga.kind = 'recharge')
      AND NOT EXISTS (
          SELECT 1 FROM outlast_outbox message
          WHERE message.kind IN (
              'check-membership',
              'check-registered-bank-account',
              'request-firm-banking',
              'inquire-firm-banking',
              'rollback-firm-banking',
              'wallet-recharged'
          )
      )
      AND NOT EXISTS (
          SELECT 1 FROM outlast_deadline deadline
          WHERE deadline.kind = 'durably-saga:recharge'
      )
      AND NOT EXISTS (
          SELECT 1 FROM approval_request approval
          WHERE approval.action = 'RESOLVE_RECHARGE_REVIEW'
      )
      AND NOT EXISTS (SELECT 1 FROM wallet_recharged_set_aside)
    RETURNING closed_at
)
INSERT INTO top_up_retirement (
    retirement_id,
    method,
    drain_version,
    admission_closed_at,
    certified_by,
    reason_code,
    reason_note,
    drain,
    legacy_top_ups,
    notices_expected,
    notice_set_digest,
    notice_evidence_digest,
    notice_evidence_reference
)
SELECT
    gen_random_uuid(),
    'FRESH_INSTALL',
    2,
    closed.closed_at,
    'money-service',
    'FRESH_INSTALL',
    'Migration 0083 found nothing of a top-up that money-service started in this database, so there was nothing to retire.',
    jsonb_build_object(
        'version', 2,
        'running', 0,
        'inReview', 0,
        'unsettled', 0,
        'held', 0,
        'refunds', 0,
        'messages', 0,
        'deadlines', 0,
        'approvals', 0,
        'setAside', 0,
        'notices', 0,
        'unknown', 0,
        'startsTopUps', false
    ),
    0,
    0,
    '1eba745cc84d5fee0c6465016ef2f0a02990243ed4448b8f9cb1a55112976b5c',
    '1eba745cc84d5fee0c6465016ef2f0a02990243ed4448b8f9cb1a55112976b5c',
    'No notice was set aside or sent again, so there is no evidence to keep.'
FROM closed;
