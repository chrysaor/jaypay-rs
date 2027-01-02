mod support;

use std::collections::BTreeSet;

use sqlx::{Connection, PgConnection};
use support::{ADMINISTRATOR, Postgres, SERVICE};

const INSERT_ONLY: &[&str] = &[
    "account_balance_recount",
    "approval_decision",
    "bank_balance_accepted_basis",
    "bank_balance_checkpoint_candidate",
    "bank_balance_checkpoint_repair_read",
    "bank_balance_checkpoint_replacement",
    "bank_balance_checkpoint_restart",
    "bank_balance_comparison_revision",
    "bank_balance_difference_change",
    "bank_balance_integrity_event",
    "bank_balance_integrity_event_batch",
    "bank_balance_integrity_finding",
    "bank_balance_late_entry_check",
    "bank_balance_observation",
    "bank_balance_sum_verification",
    "cash_allocation",
    "cash_allocation_bank",
    "cash_bridge_result",
    "cash_genesis",
    "cash_internal_pair",
    "cash_statement_pin",
    "cash_statement_taken",
    "expected_cash_movement",
    "ledger_adjustment",
    "ledger_adjustment_request",
    "ledger_fact",
    "ledger_kept_sum",
    "ledger_reconciliation_finding",
    "ledger_reconciliation_merchant_difference",
    "ledger_reconciliation_total",
    "ledger_seal",
    "ledger_top_up_opened",
    "merchant_receivable_posting",
    "merchant_receivable_request",
    "outlast_event",
    "payment_refund",
    "payout_batch",
    "payout_batch_draft",
    "payout_batch_evidence",
    "payout_batch_hold_release",
    "payout_batch_input",
    "payout_batch_item",
    "payout_batch_recheck",
    "payout_batch_reservation",
    "payout_batch_work",
    "payout_block_event",
    "payout_cancellation",
    "payout_control_activation",
    "payout_evidence_hold",
    "payout_merchant_limit_change",
    "payout_movement",
    "payout_obligation",
    "payout_reservation",
    "payout_return",
    "review_action",
    "scheduled_job_change",
    "staff_alone_action",
    "top_up_retirement",
    "wallet_reserved_recount",
];

const CHANGED: &[&str] = &[
    "account_balance",
    "bank_balance_checkpoint_repair",
    "bank_balance_checkpoint_request",
    "bank_balance_checkpoint_verification",
    "bank_balance_comparison",
    "bank_balance_coverage_obligation",
    "bank_balance_difference",
    "bank_balance_generation",
    "bank_balance_recount_work",
    "bank_balance_revision_work",
    "bank_claim",
    "entry_not_posted",
    "ledger_command",
    "ledger_hold",
    "ledger_reconciliation_run",
    "payout_block",
    "payout_control_command",
    "scheduled_job_run",
    "wallet",
    "wallet_change",
];

const CHANGED_NEVER_ADDED: &[&str] = &[
    "bank_balance_checkpoint_state",
    "payout_control",
    "scheduled_job",
];

const DELETED_FROM: &[&str] = &[
    "ledger_account_sum",
    "outlast_deadline",
    "outlast_inbox",
    "outlast_outbox",
    "outlast_projection",
    "outlast_saga",
    "payout_batch_wait",
    "payout_obligation_unproven",
    "refund_line_unproven",
];

const READ_ONLY: &[&str] = &[
    "_sqlx_migrations",
    "bank_balance_checkpoint_activation",
    "merchant_receivable_check",
    "payout_batch_limit_receipt",
    "payout_batch_limit_request",
    "payout_merchant_limit",
    "payout_total_limit",
];

const LIMIT_OF_ONE_MERCHANT: &str = "payout_limit_of_one_merchant";

const COLUMNS: &[(&str, &str, &[&str])] = &[
    ("ledger_entry", "INSERT", &["entry_key", "recorded_at"]),
    (
        "ledger_line",
        "INSERT",
        &["entry_key", "account_type", "account_owner", "amount"],
    ),
    (
        "approval_request",
        "INSERT",
        &[
            "action",
            "subject",
            "amount",
            "needed",
            "why",
            "requested_by",
            "reason_code",
            "reason",
            "reference",
            "detail",
            "status",
        ],
    ),
    (
        "approval_request",
        "UPDATE",
        &["status", "approved_at", "ended_at", "outcome"],
    ),
    ("bank_balance_checkpoint", "UPDATE", &["row_lock_permit"]),
    ("payout_budget_limit", "UPDATE", &["round_id"]),
    (
        "payout_batch",
        "UPDATE",
        &["closed_at", "closed_as", "of_the_account"],
    ),
    (
        "payout_batch_draft",
        "UPDATE",
        &[
            "passed_order",
            "payments",
            "amount",
            "served_at",
            "sealed_at",
            "dropped_at",
            "dropped_because",
            "emptied_at",
            "stopped_at",
            "stopped_because",
            "stopped_at_payment",
        ],
    ),
    (
        "payout_batch_evidence",
        "UPDATE",
        &[
            "ended_at",
            "ended_because",
            "ended_by_recheck",
            "ended_by_release",
        ],
    ),
    ("payout_batch_item", "UPDATE", &["released_at"]),
    (
        "payout_batch_work",
        "UPDATE",
        &[
            "through_payment_id",
            "payments",
            "amount",
            "served_at",
            "done_at",
            "stopped_at",
            "stopped_because",
            "stopped_at_payment",
        ],
    ),
    (
        "payout_usage",
        "UPDATE",
        &["round_id", "round_amount", "unresolved_amount"],
    ),
    (
        "cash_pass",
        "UPDATE",
        &[
            "lease_id",
            "leased_by",
            "leased_until",
            "looked_at",
            "incomplete_reason",
            "incomplete_day",
            "incomplete_since",
            "stopped_on",
            "stopped_times",
            "read_again_at",
            "walked_to",
            "walked_incarnation",
        ],
    ),
    (
        "cash_item",
        "UPDATE",
        &[
            "statement_day",
            "statement_revision",
            "request_id",
            "amount",
            "occurred_at",
            "first_day",
            "state",
            "detail",
            "judged_at",
            "closed_at",
        ],
    ),
];

const INSERTED_WITH_COLUMNS: &[&str] = &["bank_balance_checkpoint", "cash_item"];

const SELECTED_WITH_COLUMNS: &[&str] = &[
    "ledger_entry",
    "ledger_line",
    "approval_request",
    "payout_budget_limit",
    "payout_usage",
    "cash_pass",
];

const FUNCTIONS: &[&str] = &[
    "approval_decision_is_kept",
    "bank_balance_comparison_is_kept",
    "bank_balance_difference_change_is_kept",
    "bank_balance_difference_keeps_its_facts",
    "ledger_adjustment_is_kept",
    "review_action_is_kept",
];

fn listed() -> BTreeSet<String> {
    let tables = |names: &[&str], privileges: &[&str]| {
        names
            .iter()
            .flat_map(|name| {
                privileges
                    .iter()
                    .map(move |privilege| format!("table {name} {privilege}"))
            })
            .collect::<Vec<_>>()
    };
    let mut list = BTreeSet::new();
    list.extend(tables(INSERT_ONLY, &["SELECT", "INSERT"]));
    list.extend(tables(INSERTED_WITH_COLUMNS, &["SELECT", "INSERT"]));
    list.extend(tables(CHANGED, &["SELECT", "INSERT", "UPDATE"]));
    list.extend(tables(CHANGED_NEVER_ADDED, &["SELECT", "UPDATE"]));
    list.extend(tables(
        DELETED_FROM,
        &["SELECT", "INSERT", "UPDATE", "DELETE"],
    ));
    list.extend(tables(READ_ONLY, &["SELECT"]));
    list.extend(tables(SELECTED_WITH_COLUMNS, &["SELECT"]));
    for (table, privilege, columns) in COLUMNS {
        list.extend(
            columns
                .iter()
                .map(|column| format!("column {table}.{column} {privilege}")),
        );
    }
    list.extend(
        FUNCTIONS
            .iter()
            .map(|function| format!("function {function}() EXECUTE")),
    );
    list.extend(
        [
            INSERT_ONLY,
            INSERTED_WITH_COLUMNS,
            CHANGED,
            CHANGED_NEVER_ADDED,
            DELETED_FROM,
            READ_ONLY,
            SELECTED_WITH_COLUMNS,
            &[LIMIT_OF_ONE_MERCHANT],
        ]
        .concat()
        .iter()
        .map(|relation| format!("relation {relation}")),
    );
    list.extend(tables(
        &[LIMIT_OF_ONE_MERCHANT],
        &["SELECT", "INSERT", "DELETE"],
    ));
    list.insert(format!("column {LIMIT_OF_ONE_MERCHANT}.maximum UPDATE"));
    list.insert("sequence payout_batch_order USAGE".to_owned());
    list.insert("schema public USAGE".to_owned());
    list.insert("database money CONNECT".to_owned());
    list
}

const HELD: &str = "\
WITH relations AS ( \
  SELECT c.oid, c.relname FROM pg_class c \
  WHERE c.relnamespace = 'public'::regnamespace AND c.relkind IN ('r', 'p', 'v', 'm', 'f') \
), table_privileges AS ( \
  SELECT relations.relname, privilege FROM relations \
  CROSS JOIN unnest(ARRAY['SELECT', 'INSERT', 'UPDATE', 'DELETE', 'TRUNCATE', 'REFERENCES', \
    'TRIGGER', 'MAINTAIN']) AS privilege \
  WHERE has_table_privilege($1, relations.oid, privilege) \
) \
SELECT format('table %s %s', relname, privilege) FROM table_privileges \
UNION ALL \
SELECT format('relation %s', relname) FROM relations \
UNION ALL \
SELECT format('column %s.%s %s', relations.relname, a.attname, privilege) FROM relations \
JOIN pg_attribute a ON a.attrelid = relations.oid AND a.attnum > 0 AND NOT a.attisdropped \
CROSS JOIN unnest(ARRAY['INSERT', 'UPDATE', 'REFERENCES']) AS privilege \
WHERE has_column_privilege($1, relations.oid, a.attnum, privilege) \
  AND NOT has_table_privilege($1, relations.oid, privilege) \
UNION ALL \
SELECT format('column %s.%s SELECT', relations.relname, a.attname) FROM relations \
JOIN pg_attribute a ON a.attrelid = relations.oid AND a.attnum > 0 AND NOT a.attisdropped \
WHERE has_column_privilege($1, relations.oid, a.attnum, 'SELECT') \
  AND NOT has_table_privilege($1, relations.oid, 'SELECT') \
UNION ALL \
SELECT format('sequence %s %s', c.relname, privilege) FROM pg_class c \
CROSS JOIN unnest(ARRAY['USAGE', 'SELECT', 'UPDATE']) AS privilege \
WHERE c.relnamespace = 'public'::regnamespace AND c.relkind = 'S' \
  AND has_sequence_privilege($1, c.oid, privilege) \
UNION ALL \
SELECT format('function %s EXECUTE', p.oid::regprocedure) FROM pg_proc p \
WHERE p.pronamespace = 'public'::regnamespace AND has_function_privilege($1, p.oid, 'EXECUTE') \
UNION ALL \
SELECT format('schema public %s', privilege) FROM unnest(ARRAY['USAGE', 'CREATE']) AS privilege \
WHERE has_schema_privilege($1, 'public', privilege) \
UNION ALL \
SELECT format('database %s %s', current_database(), privilege) \
FROM unnest(ARRAY['CONNECT', 'CREATE', 'TEMPORARY']) AS privilege \
WHERE has_database_privilege($1, current_database(), privilege)";

async fn held_by(postgres: &Postgres, role: &str) -> BTreeSet<String> {
    let mut connection = PgConnection::connect(&postgres.owner_url).await.unwrap();
    sqlx::query_scalar(HELD)
        .bind(role)
        .fetch_all(&mut connection)
        .await
        .unwrap()
        .into_iter()
        .collect()
}

#[tokio::test]
async fn the_service_holds_exactly_the_privileges_of_the_list() {
    let postgres = Postgres::start().await;

    let held = held_by(&postgres, SERVICE).await;
    let listed = listed();

    let missing: Vec<_> = listed.difference(&held).collect();
    let beyond: Vec<_> = held.difference(&listed).collect();
    assert!(
        missing.is_empty() && beyond.is_empty(),
        "missing {missing:#?}\nbeyond the list {beyond:#?}"
    );
}

#[tokio::test]
async fn the_service_grants_nothing_on_and_owns_nothing() {
    let postgres = Postgres::start().await;
    let mut connection = PgConnection::connect(&postgres.owner_url).await.unwrap();

    let with_grant_option: Vec<String> = sqlx::query_scalar(
        "SELECT c.relname::text FROM pg_class c, aclexplode(c.relacl) acl \
         WHERE c.relnamespace = 'public'::regnamespace AND acl.grantee = $1::regrole AND acl.is_grantable \
         UNION ALL \
         SELECT format('%s.%s', c.relname, a.attname) FROM pg_attribute a \
         JOIN pg_class c ON c.oid = a.attrelid, aclexplode(a.attacl) acl \
         WHERE c.relnamespace = 'public'::regnamespace AND acl.grantee = $1::regrole AND acl.is_grantable \
         UNION ALL \
         SELECT p.proname::text FROM pg_proc p, aclexplode(p.proacl) acl \
         WHERE acl.grantee = $1::regrole AND acl.is_grantable \
         UNION ALL \
         SELECT n.nspname::text FROM pg_namespace n, aclexplode(n.nspacl) acl \
         WHERE acl.grantee = $1::regrole AND acl.is_grantable \
         UNION ALL \
         SELECT d.datname::text FROM pg_database d, aclexplode(d.datacl) acl \
         WHERE acl.grantee = $1::regrole AND acl.is_grantable",
    )
    .bind(SERVICE)
    .fetch_all(&mut connection)
    .await
    .unwrap();
    let owned: Vec<String> = sqlx::query_scalar(
        "SELECT c.relname::text FROM pg_class c WHERE c.relowner = $1::regrole \
         UNION ALL SELECT p.proname::text FROM pg_proc p WHERE p.proowner = $1::regrole \
         UNION ALL SELECT d.datname::text FROM pg_database d WHERE d.datdba = $1::regrole \
         UNION ALL SELECT n.nspname::text FROM pg_namespace n WHERE n.nspowner = $1::regrole",
    )
    .bind(SERVICE)
    .fetch_all(&mut connection)
    .await
    .unwrap();
    let becomes: Vec<String> = sqlx::query_scalar(
        "SELECT rolname::text FROM pg_roles \
         WHERE rolname <> $1 AND (pg_has_role($1, oid, 'USAGE') OR pg_has_role($1, oid, 'SET'))",
    )
    .bind(SERVICE)
    .fetch_all(&mut connection)
    .await
    .unwrap();
    let attributes: (bool, bool, bool, bool, bool, bool) = sqlx::query_as(
        "SELECT rolsuper, rolcreatedb, rolcreaterole, rolreplication, rolbypassrls, rolinherit \
         FROM pg_roles WHERE rolname = $1",
    )
    .bind(SERVICE)
    .fetch_one(&mut connection)
    .await
    .unwrap();

    assert_eq!(with_grant_option, Vec::<String>::new());
    assert_eq!(owned, Vec::<String>::new());
    assert_eq!(becomes, Vec::<String>::new());
    assert_eq!(attributes, (false, false, false, false, false, false));
}

#[tokio::test]
async fn every_object_of_the_schema_belongs_to_the_owner_and_clickhouse_still_reads_the_journal() {
    let postgres = Postgres::start().await;
    let mut connection = PgConnection::connect(&postgres.owner_url).await.unwrap();

    let elsewhere: Vec<String> = sqlx::query_scalar(
        "SELECT c.relname::text FROM pg_class c \
         WHERE c.relnamespace = 'public'::regnamespace AND c.relowner <> 'money_owner'::regrole \
         UNION ALL SELECT p.proname::text FROM pg_proc p \
         WHERE p.pronamespace = 'public'::regnamespace AND p.proowner <> 'money_owner'::regrole",
    )
    .fetch_all(&mut connection)
    .await
    .unwrap();
    let clickhouse_reads: bool = sqlx::query_scalar(
        "SELECT has_table_privilege('clickhouse_money', 'ledger_entry', 'SELECT') \
           AND has_table_privilege('clickhouse_money', 'ledger_line', 'SELECT')",
    )
    .fetch_one(&mut connection)
    .await
    .unwrap();

    assert_eq!(elsewhere, Vec::<String>::new());
    assert!(clickhouse_reads);
    assert_ne!(ADMINISTRATOR, SERVICE);
}

fn code_of(failure: sqlx::Error) -> String {
    failure
        .as_database_error()
        .and_then(|database| database.code())
        .map(|code| code.into_owned())
        .unwrap_or_else(|| format!("not a refusal of the database: {failure}"))
}

const REFUSED: &str = "42501";

#[tokio::test]
async fn the_service_is_refused_what_would_rewrite_the_journal_or_widen_what_it_holds() {
    let postgres = Postgres::start().await;
    let mut owner = PgConnection::connect(&postgres.owner_url).await.unwrap();
    sqlx::query("INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('kept', now())")
        .execute(&mut owner)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
         VALUES ('kept', 'WALLET', 'someone', 1), ('kept', 'CASH', 'bank', -1)",
    )
    .execute(&mut owner)
    .await
    .unwrap();
    let mut service = PgConnection::connect(&postgres.url).await.unwrap();

    let attempts = [
        "UPDATE ledger_line SET amount = amount",
        "UPDATE ledger_entry SET recorded_at = recorded_at",
        "DELETE FROM ledger_line",
        "DELETE FROM ledger_entry",
        "TRUNCATE ledger_line",
        "TRUNCATE ledger_entry",
        "INSERT INTO ledger_entry (entry_key, recorded_at, posting_xid) VALUES ('named', now(), pg_current_xact_id())",
        "INSERT INTO ledger_line (line_id, entry_key, account_type, account_owner, amount) VALUES (1, 'kept', 'CASH', 'bank', 0)",
        "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency) VALUES ('kept', 'CASH', 'bank', 0, 'KRW')",
        "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, posting_xid) VALUES ('kept', 'CASH', 'bank', 0, pg_current_xact_id())",
        "UPDATE ledger_kept_sum SET entries = entries",
        "DELETE FROM ledger_kept_sum",
        "TRUNCATE ledger_kept_sum CASCADE",
        "UPDATE ledger_seal SET agrees = agrees",
        "DELETE FROM ledger_seal",
        "TRUNCATE ledger_seal",
        "TRUNCATE ledger_account_sum",
        "UPDATE ledger_reconciliation_total SET kept_total = kept_total",
        "UPDATE approval_request SET amount = amount",
        "UPDATE payout_budget_limit SET round_amount = 1",
        "UPDATE payout_budget_limit SET unresolved_count = 1",
        "UPDATE bank_balance_checkpoint SET watermark = watermark",
        "SET ROLE money_owner",
        "CREATE TABLE widened (id int)",
        "CREATE TEMP TABLE widened (id int)",
        "ALTER TABLE ledger_line DISABLE TRIGGER ALL",
        "LOCK TABLE ledger_entry IN SHARE MODE",
    ];
    let mut answered = Vec::new();
    for attempt in attempts {
        let mut alone = service.begin().await.unwrap();
        let failure = sqlx::raw_sql(attempt).execute(&mut *alone).await.err();
        answered.push((attempt, failure.map(code_of)));
    }

    let not_refused: Vec<_> = answered
        .iter()
        .filter(|(_, code)| code.as_deref() != Some(REFUSED))
        .collect();
    assert!(not_refused.is_empty(), "{not_refused:#?}");
}

#[tokio::test]
async fn the_service_posts_an_entry_without_naming_what_the_server_gives() {
    let postgres = Postgres::start().await;
    let mut service = PgConnection::connect(&postgres.url).await.unwrap();

    let mut transaction = service.begin().await.unwrap();
    sqlx::query("INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('posted', now())")
        .execute(&mut *transaction)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount) \
         VALUES ('posted', 'WALLET', 'someone', 1), ('posted', 'CASH', 'bank', -1)",
    )
    .execute(&mut *transaction)
    .await
    .unwrap();
    transaction.commit().await.unwrap();
    let given: (i64, bool) = sqlx::query_as(
        "SELECT count(*), bool_and(line.posting_xid = entry.posting_xid) FROM ledger_line line \
         JOIN ledger_entry entry ON entry.entry_key = line.entry_key WHERE entry.entry_key = 'posted'",
    )
    .fetch_one(&mut service)
    .await
    .unwrap();

    assert_eq!(given, (2, true));
}

const LIMITS_KEPT: &str = "SELECT jsonb_build_array(
    (SELECT jsonb_object_agg(coalesce(merchant_id::text, 'default'), maximum) FROM payout_merchant_limit),
    (SELECT jsonb_build_array(round_amount, unresolved_amount, largest_by_one_person) FROM payout_total_limit),
    (SELECT jsonb_agg(jsonb_build_array(command_key, own_before, own_after)) FROM payout_merchant_limit_change))";

#[tokio::test]
async fn the_service_writes_the_limit_of_a_merchant_and_never_the_default_a_total_or_what_was_kept()
{
    let postgres = Postgres::start().await;
    let mut owner = PgConnection::connect(&postgres.owner_url).await.unwrap();
    let mut service = PgConnection::connect(&postgres.url).await.unwrap();
    let as_the_default =
        sqlx::raw_sql("INSERT INTO payout_limit_of_one_merchant VALUES ('KRW', NULL, 1)")
            .execute(&mut service)
            .await
            .unwrap_err();
    assert_eq!(code_of(as_the_default), "44000");
    sqlx::raw_sql(
        "INSERT INTO payout_total_limit VALUES ('KRW', 900, 800, 700);
         INSERT INTO payout_merchant_limit VALUES ('KRW', NULL, 500)",
    )
    .execute(&mut owner)
    .await
    .unwrap();

    for allowed in [
        "INSERT INTO payout_limit_of_one_merchant VALUES ('KRW', 42, 100)",
        "UPDATE payout_limit_of_one_merchant SET maximum = 200 WHERE merchant_id = 42",
        "INSERT INTO payout_limit_of_one_merchant VALUES ('KRW', 42, 300)
             ON CONFLICT (currency, merchant_id) DO UPDATE SET maximum = excluded.maximum",
        "INSERT INTO payout_limit_of_one_merchant VALUES ('KRW', 43, 100)",
        "DELETE FROM payout_limit_of_one_merchant WHERE merchant_id = 43",
        "INSERT INTO payout_merchant_limit_change
             (command_key, merchant_id, currency, own_before, own_after, default_then, staff, reason_code, reason)
             VALUES ('kept', 42, 'KRW', NULL, 300, 500, 'kim', 'OTHER', 'Sales grew')",
    ] {
        sqlx::raw_sql(allowed)
            .execute(&mut service)
            .await
            .unwrap_or_else(|failure| panic!("{allowed}: {failure}"));
    }
    let kept: serde_json::Value = sqlx::query_scalar(LIMITS_KEPT)
        .fetch_one(&mut owner)
        .await
        .unwrap();
    assert_eq!(
        kept,
        serde_json::json!([{"default": 500, "42": 300}, [900, 800, 700], [["kept", null, 300]]])
    );

    let not_allowed = "42501";
    let attempts = [
        (
            "UPDATE payout_limit_of_one_merchant SET merchant_id = NULL WHERE merchant_id = 42",
            not_allowed,
        ),
        (
            "UPDATE payout_limit_of_one_merchant SET currency = 'KRW' WHERE merchant_id = 42",
            not_allowed,
        ),
        (
            "INSERT INTO payout_merchant_limit VALUES ('KRW', 44, 1)",
            not_allowed,
        ),
        ("UPDATE payout_merchant_limit SET maximum = 1", not_allowed),
        ("DELETE FROM payout_merchant_limit", not_allowed),
        ("TRUNCATE payout_merchant_limit", not_allowed),
        (
            "UPDATE payout_total_limit SET largest_by_one_person = 1",
            not_allowed,
        ),
        (
            "UPDATE payout_total_limit SET round_amount = 1",
            not_allowed,
        ),
        (
            "UPDATE payout_total_limit SET unresolved_amount = 1",
            not_allowed,
        ),
        (
            "INSERT INTO payout_total_limit VALUES ('KRW', 1, 1, 1)",
            not_allowed,
        ),
        ("DELETE FROM payout_total_limit", not_allowed),
        (
            "UPDATE payout_merchant_limit_change SET staff = 'lee'",
            not_allowed,
        ),
        ("DELETE FROM payout_merchant_limit_change", not_allowed),
        ("TRUNCATE payout_merchant_limit_change", not_allowed),
        (
            "INSERT INTO payout_batch_limit_receipt VALUES ('kept', 1, 'kim', 10)",
            not_allowed,
        ),
        ("DELETE FROM payout_batch_limit_request", not_allowed),
    ];
    let mut answered = Vec::new();
    for (attempt, code) in attempts {
        let mut alone = service.begin().await.unwrap();
        let failure = sqlx::raw_sql(attempt).execute(&mut *alone).await.err();
        answered.push((attempt, code, failure.map(code_of)));
    }
    let not_refused: Vec<_> = answered
        .iter()
        .filter(|(_, code, answered)| answered.as_deref() != Some(*code))
        .collect();
    assert!(not_refused.is_empty(), "{not_refused:#?}");

    for through_the_view in [
        "UPDATE payout_limit_of_one_merchant SET maximum = 1 WHERE merchant_id IS NULL",
        "DELETE FROM payout_limit_of_one_merchant WHERE merchant_id IS NULL",
    ] {
        let touched = sqlx::raw_sql(through_the_view)
            .execute(&mut service)
            .await
            .unwrap()
            .rows_affected();
        assert_eq!(touched, 0, "{through_the_view}");
    }
    let after: serde_json::Value = sqlx::query_scalar(LIMITS_KEPT)
        .fetch_one(&mut owner)
        .await
        .unwrap();
    assert_eq!(after, kept);
}
