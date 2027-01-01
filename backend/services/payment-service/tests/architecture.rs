use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
};

#[path = "support/written.rs"]
mod written;

use written::{A_ROW, Found, Tables, Write, tables_left_by, writes_in};

fn source(file: &str) -> String {
    fs::read_to_string(format!("{}/src/{file}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

fn uses(source: &str) -> Vec<&str> {
    source
        .lines()
        .map(str::trim)
        .filter(|line| {
            line.starts_with("use ") || line.contains("crate::") || line.contains("super::")
        })
        .collect()
}

fn uses_of(file: &str) -> Vec<String> {
    uses(&source(file))
        .into_iter()
        .map(|line| format!("{file}: {line}"))
        .collect()
}

#[test]
fn the_domain_depends_on_neither_the_application_nor_an_adapter_nor_a_framework() {
    for line in [
        "domain.rs",
        "domain/currency.rs",
        "domain/ledger_check.rs",
        "domain/payment_method.rs",
        "domain/payout_day.rs",
        "domain/payout_limit.rs",
        "domain/refund_check.rs",
        "domain/report.rs",
        "domain/webhook.rs",
    ]
    .iter()
    .flat_map(|file| uses_of(file))
    {
        for outside in [
            "application",
            "adapter",
            "axum",
            "reqwest",
            "jaypay_common",
            "tracing",
            "serde",
            "sqlx",
        ] {
            assert!(!line.contains(outside), "{line}");
        }
    }
}

#[test]
fn the_application_depends_on_no_adapter_and_no_framework() {
    for line in sources()
        .keys()
        .filter(|file| file.starts_with("application"))
        .flat_map(|file| uses_of(file))
    {
        for outside in [
            "adapter",
            "axum",
            "reqwest",
            "jaypay_common",
            "serde",
            "sqlx",
        ] {
            assert!(!line.contains(outside), "{line}");
        }
    }
}

const SETTLEMENT_USE_CASES: [&str; 7] = [
    "application/adoption.rs",
    "application/batches.rs",
    "application/ledger_answers.rs",
    "application/payout_control.rs",
    "application/payout_limits.rs",
    "application/reconciliation.rs",
    "application/settlement.rs",
];

const NOT_FOR_SETTLEMENT: [&str; 16] = [
    "ApiKeys",
    "Bank",
    "Encryption",
    "Members",
    "Merchants",
    "PaymentService",
    "PaymentUseCases",
    "Payments",
    "RefundLedger",
    "Refunds",
    "Sessions",
    "Store",
    "Wallet",
    "WebhookSender",
    "WebhookStore",
    "WebhookUseCases",
];

#[test]
fn every_file_of_the_use_cases_of_settlement_is_listed() {
    let naming: Vec<String> = sources()
        .into_iter()
        .filter(|(file, text)| {
            file.starts_with("application/") && text.contains("SettlementService<")
        })
        .map(|(file, _)| file)
        .collect();
    assert_eq!(naming, SETTLEMENT_USE_CASES);
}

#[test]
fn the_use_cases_of_settlement_name_no_port_of_the_members_the_webhooks_and_the_payments() {
    for file in SETTLEMENT_USE_CASES {
        let text = source(file);
        let named: Vec<&str> = text
            .split(|letter: char| !letter.is_alphanumeric() && letter != '_')
            .filter(|word| NOT_FOR_SETTLEMENT.contains(word))
            .collect();
        assert!(named.is_empty(), "{file} names {named:?}");
    }
}

const SETTLEMENT_WEB: [(&str, &[&str]); 4] = [
    ("adapter/web/payout_authority.rs", &["routes"]),
    ("adapter/web/payout_limits.rs", &["routes"]),
    ("adapter/web/payout_progress.rs", &[]),
    (
        "adapter/web/settlement.rs",
        &["payable", "payouts_of", "reconciliation_of", "settle_again"],
    ),
];

const THE_PAYMENTS_IN_THE_WEB: [&str; 3] = ["PaymentUseCases", "Served", "Web"];

fn items(source: &str) -> Vec<String> {
    let mut items: Vec<String> = Vec::new();
    for line in source.lines() {
        let starts = line.starts_with(|letter: char| letter.is_ascii_lowercase())
            && !line.starts_with("where");
        match items.last_mut() {
            Some(item) if !starts => {
                item.push('\n');
                item.push_str(line);
            }
            _ => items.push(line.to_owned()),
        }
    }
    items
}

fn named(item: &str) -> &str {
    let first = item.lines().next().unwrap();
    first
        .split_once("fn ")
        .map_or(first, |(_, after)| after.split(['<', '(']).next().unwrap())
}

#[test]
fn the_web_of_settlement_calls_the_payments_only_where_it_is_listed() {
    for (file, listed) in SETTLEMENT_WEB {
        let text = source(file);
        let mut reaching: Vec<String> = items(&text)
            .iter()
            .filter(|item| !item.starts_with("use "))
            .filter(|item| {
                item.split(|letter: char| !letter.is_alphanumeric() && letter != '_')
                    .any(|word| THE_PAYMENTS_IN_THE_WEB.contains(&word))
            })
            .map(|item| named(item).to_owned())
            .collect();
        reaching.sort();
        assert_eq!(reaching, listed, "{file}");
    }
}

#[test]
fn the_reason_of_an_action_of_staff_is_read_by_the_one_reader_of_jaypay_common() {
    for file in ["adapter/web.rs", "adapter/approvals.rs"] {
        let text = source(file);
        for spelled in [
            "REVIEW_REASON_REQUIRED",
            "REVIEW_REASON_CODE_UNKNOWN",
            "LIFT_REASON_REQUIRED",
        ] {
            assert!(!text.contains(spelled), "{file} spells {spelled}");
        }
    }
}

fn sources_under(folder: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources_under(&path, found);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            found.push(path);
        }
    }
}

fn sources() -> BTreeMap<String, String> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    sources_under(&root, &mut files);
    assert!(files.len() > 20, "{files:?}");
    files
        .into_iter()
        .map(|path| {
            let file = path.strip_prefix(&root).unwrap().to_str().unwrap();
            (file.to_owned(), fs::read_to_string(&path).unwrap())
        })
        .collect()
}

#[test]
fn nothing_but_the_check_and_its_list_reads_what_the_check_of_the_payments_or_its_schedule_keeps() {
    let files = sources();
    let the_payouts_of_a_batch_list_themselves =
        "INSERT INTO payment_ledger_late_payout (payment_id) SELECT payment_id FROM quoted \\";
    let mut naming = Vec::new();
    for (file, text) in files {
        if file.starts_with("adapter/ledger_pass") || file == "adapter/ledger_findings.rs" {
            continue;
        }
        for line in text.lines() {
            if line.contains("payment_ledger_") || line.contains("scheduled_job") {
                naming.push(format!("{file}: {}", line.trim()));
            }
        }
    }
    naming.sort();
    assert_eq!(
        naming,
        [format!(
            "adapter/persistence/batches.rs: {the_payouts_of_a_batch_list_themselves}"
        )]
    );
}

#[test]
fn the_stores_of_the_payouts_the_batches_and_the_exports_name_nothing_of_the_store_of_the_refunds()
{
    for file in [PAYOUTS, BATCHES, EXPORTS] {
        assert!(!source(file).contains("refunds::"), "{file}");
    }
}

struct Boundary {
    name: &'static str,
    files: &'static [&'static str],
    tables: &'static [&'static str],
    columns: &'static [(&'static str, &'static [&'static str])],
}

const PAYMENTS: &str = "adapter/persistence/payments.rs";
const REFUNDS: &str = "adapter/persistence/refunds.rs";
const MERCHANTS: &str = "adapter/persistence/merchants.rs";
const PAYOUTS: &str = "adapter/persistence/payouts.rs";
const BATCHES: &str = "adapter/persistence/batches.rs";
const EXPORTS: &str = "adapter/persistence/exports.rs";
const PUBLIC_IDS: &str = "adapter/persistence/public_ids.rs";

const BOUNDARIES: [Boundary; 4] = [
    Boundary {
        name: "payment",
        files: &[PAYMENTS, REFUNDS],
        tables: &[
            "checkout_session",
            "merchant_refund_control",
            "merchant_refund_control_change",
            "refund",
            "refund_approval",
        ],
        columns: &[(
            "payment",
            &[
                A_ROW,
                "approved_at",
                "close_acknowledged_at",
                "close_requested_at",
                "currency",
                "fee",
                "fee_rate_basis_points",
                "franchise_id",
                "order_id",
                "payment_id",
                "payment_method",
                "payment_status",
                "payout",
                "public_id",
                "refund_count",
                "refunded_amount",
                "refunded_fee",
                "request_id",
                "request_membership_id",
                "request_price",
                "requested_at",
                "sweep_attempts",
            ],
        )],
    },
    Boundary {
        name: "merchant",
        files: &[
            MERCHANTS,
            "adapter/first_payout_account_named.rs",
            "adapter/first_payout_accounts.rs",
            "adapter/payout_account_seed.rs",
            "adapter/persistence/webhooks.rs",
        ],
        tables: &[
            "first_payout_account",
            "merchant_admission",
            "merchant_api_key",
            "merchant_api_key_change",
            "merchant_term_change",
            "webhook_delivery",
            "webhook_delivery_action",
            "webhook_endpoint",
            "webhook_endpoint_change",
            "webhook_event",
        ],
        columns: &[(
            "merchant",
            &[
                A_ROW,
                "fee_rate_basis_points",
                "merchant_id",
                "merchant_status",
            ],
        )],
    },
    Boundary {
        name: "settlement",
        files: &[
            PAYOUTS,
            BATCHES,
            "adapter/persistence/authority.rs",
            EXPORTS,
            "adapter/persistence/reconciliations.rs",
        ],
        tables: &[
            "merchant_reconciliation_mismatch",
            "merchant_reconciliation_run",
            "merchant_reconciliation_schedule",
            "merchant_reconciliation_schedule_change",
            "payout_authority",
            "payout_authority_change",
            "payout_batch",
            "payout_batch_payment",
            "payout_batch_wait",
            "payout_block_read",
            "payout_control_read",
            "payout_effect_permit",
            "payout_preparation",
            "payout_return_walk",
            "settlement_export",
        ],
        columns: &[
            (
                "payment",
                &[
                    "payout_fee",
                    "payout_offset",
                    "payout_owed",
                    "payout_posted_at",
                    "payout_quote",
                    "payout_stale_owed",
                    "payout_started_at",
                    "settled_at",
                    "settlement_held_at",
                    "settlement_hold",
                ],
            ),
            ("merchant", &["negative_balance_since"]),
        ],
    },
    Boundary {
        name: "check against the ledger",
        files: &[
            "adapter/ledger_findings.rs",
            "adapter/ledger_pass.rs",
            "adapter/ledger_pass/lap.rs",
            "adapter/ledger_pass/refunds.rs",
            "adapter/ledger_pass/walk.rs",
        ],
        tables: &[
            "payment_ledger_finding",
            "payment_ledger_finding_action",
            "payment_ledger_lap",
            "payment_ledger_late_debit",
            "payment_ledger_late_payout",
            "payment_ledger_late_refund",
            "payment_ledger_pass",
        ],
        columns: &[],
    },
];

const ADDED_TO_BY_EVERY_BOUNDARY: [&str; 1] = ["review_action"];

const WRITTEN_BY_A_LIBRARY: [&str; 6] = [
    "approval_decision",
    "approval_request",
    "outlast_outbox",
    "scheduled_job",
    "scheduled_job_change",
    "scheduled_job_run",
];

const WRITTEN_BY_NOBODY: [&str; 6] = [
    "old_payout",
    "old_payout_handover",
    "payout",
    "payout_payment",
    "payout_stop",
    "refund_line_authority",
];

type Crossing = (String, String, BTreeSet<String>);

const LEFT_TO_CROSS: [(&str, &str, &[&str]); 5] = [
    (
        BATCHES,
        "payment",
        &[
            "UPDATE payment SET payment_status = 'SETTLED', settled_at = now() WHERE payment_id = \
         $1 AND payment_status = 'PAID' AND payout_owed = payout_offset AND payout_posted_at \
         IS NOT NULL",
        ],
    ),
    (
        BATCHES,
        "payment",
        &[
            "UPDATE payment SET payment_status = 'SETTLED', settled_at = statement_timestamp() \
         WHERE payment_id = ANY($1) AND payment_status = 'PAID' AND payout_posted_at IS NOT \
         NULL",
        ],
    ),
    (
        BATCHES,
        "payment_ledger_late_payout",
        &[
            "INSERT INTO payment_ledger_late_payout (payment_id) SELECT payment_id FROM quoted ON \
         CONFLICT DO NOTHING",
        ],
    ),
    (
        PUBLIC_IDS,
        "payment",
        &[
            "UPDATE payment SET public_id = made.public_id FROM unnest($1::bigint[], $2::uuid[]) \
         AS made (id, public_id) WHERE payment.payment_id = made.id AND payment.public_id IS \
         NULL",
        ],
    ),
    (
        PUBLIC_IDS,
        "refund",
        &[
            "UPDATE refund SET public_id = made.public_id FROM unnest($1::bigint[], $2::uuid[]) \
         AS made (id, public_id) WHERE refund.refund_id = made.id AND refund.public_id IS \
         NULL",
        ],
    ),
];

fn boundary_of(file: &str) -> Option<&'static Boundary> {
    BOUNDARIES
        .iter()
        .find(|boundary| boundary.files.contains(&file))
}

fn may(write: &Write) -> bool {
    let Some(boundary) = boundary_of(&write.file) else {
        return false;
    };
    let table = write.table.as_str();
    if boundary.tables.contains(&table) {
        return true;
    }
    if ADDED_TO_BY_EVERY_BOUNDARY.contains(&table) {
        return write.statement.starts_with("INSERT INTO ")
            && !write.statement.contains(" DO UPDATE ");
    }
    boundary.columns.iter().any(|(split, owned)| {
        *split == table
            && write.columns.iter().all(|column| {
                owned.contains(&column.name.as_str())
                    && !(column.name == "payment_status" && column.value.contains("'SETTLED'"))
            })
    })
}

fn crossings(found: &Found) -> Vec<Crossing> {
    let mut spelled: BTreeMap<_, BTreeSet<String>> = BTreeMap::new();
    for write in found.writes.iter().filter(|write| !may(write)) {
        spelled
            .entry((&write.file, &write.table, &write.spelled_at))
            .or_default()
            .insert(write.statement.clone());
    }
    let mut crossings: Vec<Crossing> = spelled
        .into_iter()
        .map(|((file, table, _), statements)| (file.clone(), table.clone(), statements))
        .collect();
    crossings.sort();
    crossings
}

fn without(from: &[Crossing], taken: &[Crossing]) -> Vec<Crossing> {
    let mut rest = from.to_vec();
    for one in taken {
        if let Some(at) = rest.iter().position(|other| other == one) {
            rest.remove(at);
        }
    }
    rest
}

fn listed(crossings: &[Crossing]) -> String {
    crossings
        .iter()
        .enumerate()
        .map(|(at, (file, table, statements))| {
            format!(
                "{}. {file} writes {table}\n{}",
                at + 1,
                statements
                    .iter()
                    .map(|statement| format!("     {statement}\n"))
                    .collect::<String>()
            )
        })
        .collect()
}

fn written_by(files: &[(&str, &str)]) -> Found {
    writes_in(
        &files
            .iter()
            .map(|(file, text)| ((*file).to_owned(), (*text).to_owned()))
            .collect(),
    )
}

fn tables() -> Tables {
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
    let mut migrations: Vec<(String, String)> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "sql"))
        .map(|path| {
            (
                path.file_name().unwrap().to_str().unwrap().to_owned(),
                fs::read_to_string(&path).unwrap(),
            )
        })
        .collect();
    migrations.sort();
    assert!(migrations.len() > 50, "{}", migrations.len());
    tables_left_by(&migrations).unwrap()
}

#[test]
fn a_file_writes_only_what_its_boundary_owns_but_for_the_statements_left_to_cross() {
    let found = writes_in(&sources());
    assert!(found.writes.len() > 100, "{}", found.writes.len());
    let crossing = crossings(&found);
    let left: Vec<Crossing> = LEFT_TO_CROSS
        .iter()
        .map(|(file, table, statements)| {
            (
                (*file).to_owned(),
                (*table).to_owned(),
                statements.iter().map(|one| (*one).to_owned()).collect(),
            )
        })
        .collect();
    let new = without(&crossing, &left);
    let gone = without(&left, &crossing);
    assert!(
        new.is_empty() && gone.is_empty(),
        "{} writes cross a boundary and are not listed:\n{}\n{} are listed and cross no more:\n{}",
        new.len(),
        listed(&new),
        gone.len(),
        listed(&gone)
    );
}

#[test]
fn every_statement_that_writes_is_read() {
    let found = writes_in(&sources());
    assert!(found.unread.is_empty(), "{}", found.unread.join("\n"));
}

#[test]
fn every_table_and_every_column_of_a_table_that_is_split_has_one_owner() {
    let left = tables();
    let mut owned: Vec<&str> = BOUNDARIES
        .iter()
        .flat_map(|boundary| boundary.tables.iter().copied())
        .chain(ADDED_TO_BY_EVERY_BOUNDARY)
        .chain(WRITTEN_BY_A_LIBRARY)
        .chain(WRITTEN_BY_NOBODY)
        .collect();
    let split: BTreeSet<&str> = BOUNDARIES
        .iter()
        .flat_map(|boundary| boundary.columns.iter().map(|(table, _)| *table))
        .collect();
    owned.extend(&split);
    owned.sort_unstable();
    assert_eq!(owned, left.keys().collect::<Vec<_>>());
    for table in split {
        let mut columns: Vec<&str> = BOUNDARIES
            .iter()
            .flat_map(|boundary| boundary.columns)
            .filter(|(of, _)| *of == table)
            .flat_map(|(_, columns)| columns.iter().copied())
            .collect();
        columns.sort_unstable();
        let mut kept: Vec<&str> = left[table].iter().map(String::as_str).collect();
        kept.push(A_ROW);
        kept.sort_unstable();
        assert_eq!(columns, kept, "{table}");
    }
}

#[test]
fn every_file_of_a_boundary_is_in_one_boundary_and_writes() {
    let found = writes_in(&sources());
    let writing: BTreeSet<&str> = found
        .writes
        .iter()
        .map(|write| write.file.as_str())
        .collect();
    let mut named = BTreeSet::new();
    for boundary in &BOUNDARIES {
        for file in boundary.files {
            assert!(named.insert(*file), "{file} is in two boundaries");
            assert!(
                writing.contains(file),
                "{file} of {} writes nothing",
                boundary.name
            );
        }
    }
}

#[test]
fn a_write_over_a_boundary_is_found_however_it_is_spelled() {
    for (spelled, file, source, table) in [
        (
            "a column of the settlement",
            PAYMENTS,
            r#"sqlx::query("UPDATE payment SET payout_owed = 1 WHERE payment_id = $1")"#,
            "payment",
        ),
        (
            "one column among its own",
            PAYMENTS,
            r#"sqlx::query("UPDATE payment SET sweep_attempts = coalesce(1, 2), settlement_hold = NULL")"#,
            "payment",
        ),
        (
            "a line after a comment",
            PAYMENTS,
            r#"sqlx::query("-- the write\nUPDATE payment SET payout_owed = 1")"#,
            "payment",
        ),
        (
            "a comment that a carriage return ends",
            PAYMENTS,
            r#"sqlx::query("-- the write\rUPDATE payment SET payout_owed = 1")"#,
            "payment",
        ),
        (
            "columns set together",
            REFUNDS,
            r#"sqlx::query("UPDATE payment SET (refund_count, payout_fee) = (1, 2)")"#,
            "payment",
        ),
        (
            "an alias, a schema and ONLY",
            PAYMENTS,
            r#"sqlx::query("UPDATE ONLY public.payment AS paid SET payout_owed = 1")"#,
            "payment",
        ),
        (
            "a quoted name in small letters",
            PAYMENTS,
            r#"sqlx::query("update \"payment\" set \"payout_owed\" = 1")"#,
            "payment",
        ),
        (
            "a raw string",
            PAYMENTS,
            "sqlx::query(r#\"UPDATE payment SET payout_owed = 1\"#)",
            "payment",
        ),
        (
            "a line that goes on",
            PAYMENTS,
            "sqlx::query(\"UPDATE \\\n     payment \\\n     SET payout_owed = 1\")",
            "payment",
        ),
        (
            "an update in a common table expression",
            PAYMENTS,
            r#"sqlx::query("WITH given AS (UPDATE payment SET payout_owed = 1 RETURNING payment_id) SELECT 1")"#,
            "payment",
        ),
        (
            "an insert in a common table expression",
            BATCHES,
            r#"sqlx::query("WITH a AS (SELECT 1), b AS (INSERT INTO refund (payment_id) SELECT 1) SELECT 1")"#,
            "refund",
        ),
        (
            "an update after a common table expression",
            REFUNDS,
            r#"sqlx::query("WITH a AS (SELECT 1 AS id) UPDATE merchant SET negative_balance_since = now() FROM a")"#,
            "merchant",
        ),
        (
            "an insert",
            MERCHANTS,
            r#"sqlx::query("INSERT INTO payout_batch (batch_id) VALUES ($1)")"#,
            "payout_batch",
        ),
        (
            "an insert with a column of another",
            PAYMENTS,
            r#"sqlx::query("INSERT INTO payment (request_id, payout_owed) VALUES ($1, 1)")"#,
            "payment",
        ),
        (
            "a row of a table whose columns are split",
            BATCHES,
            r#"sqlx::query("INSERT INTO payment (payout_owed) VALUES (1)")"#,
            "payment",
        ),
        (
            "the update of a conflict",
            PAYMENTS,
            r#"sqlx::query("INSERT INTO payment (request_id) VALUES ($1) ON CONFLICT (request_id) DO UPDATE SET payout_owed = 1")"#,
            "payment",
        ),
        (
            "a delete",
            PAYOUTS,
            r#"sqlx::query("DELETE FROM refund WHERE refund_id = $1")"#,
            "refund",
        ),
        (
            "a delete of a row whose columns are split",
            BATCHES,
            r#"sqlx::query("DELETE FROM payment WHERE payment_id = $1")"#,
            "payment",
        ),
        (
            "a truncate",
            PAYOUTS,
            r#"sqlx::query("TRUNCATE TABLE payout_batch, refund")"#,
            "refund",
        ),
        (
            "a statement after another",
            PAYOUTS,
            r#"sqlx::raw_sql("SELECT 1; DELETE FROM refund")"#,
            "refund",
        ),
        (
            "pieces put together",
            PAYMENTS,
            r#"sqlx::query(concat!("UPDATE pay", "ment SET ", "payout_owed", " = 1"))"#,
            "payment",
        ),
        (
            "a table named to a macro",
            PAYMENTS,
            r#"macro_rules! of { ($table:literal, $column:literal) => { concat!("UPDATE ", $table, " SET ", $column, " = 1") }; }
               const ONE: &str = of!("payment", "payout_owed");"#,
            "payment",
        ),
        (
            "a macro in a field of another macro",
            PAYMENTS,
            r#"macro_rules! set { () => { " SET payout_owed = 1" }; }
               macro_rules! of { ($table:literal) => { Kept { fill: concat!("UPDATE ", $table, set!()) } }; }
               const ALL: [Kept; 1] = [of!("payment")];"#,
            "payment",
        ),
        (
            "a format that adds only what comes back",
            PAYMENTS,
            r#"sqlx::query(sqlx::AssertSqlSafe(format!("UPDATE payment SET payout_owed = 1 RETURNING {COLUMNS}")))"#,
            "payment",
        ),
        (
            "the word of the settlement in the status of a payment",
            PAYMENTS,
            r#"sqlx::query("UPDATE payment SET payment_status = 'SETTLED'")"#,
            "payment",
        ),
        (
            "a change of a record every boundary adds to",
            PAYMENTS,
            r#"sqlx::query("UPDATE review_action SET reason = ''")"#,
            "review_action",
        ),
        (
            "a table of a library",
            PAYOUTS,
            r#"sqlx::query("UPDATE scheduled_job SET paused = true")"#,
            "scheduled_job",
        ),
        (
            "a table nobody writes any more",
            PAYOUTS,
            r#"sqlx::query("INSERT INTO old_payout (payment_id) VALUES (1)")"#,
            "old_payout",
        ),
        (
            "a table without an owner",
            PAYOUTS,
            r#"sqlx::query("INSERT INTO payout_letter (letter_id) VALUES (1)")"#,
            "payout_letter",
        ),
        (
            "a column without an owner",
            PAYMENTS,
            r#"sqlx::query("UPDATE payment SET colour = 'red'")"#,
            "payment",
        ),
        (
            "a file without a boundary",
            "application.rs",
            r#"const KEPT: &str = "UPDATE refund SET memo = NULL";"#,
            "refund",
        ),
    ] {
        let found = written_by(&[(file, source)]);
        assert!(found.unread.is_empty(), "{spelled}: {:?}", found.unread);
        let crossing: Vec<(String, String)> = crossings(&found)
            .into_iter()
            .map(|(file, table, _)| (file, table))
            .collect();
        assert_eq!(
            crossing,
            [(file.to_owned(), table.to_owned())],
            "{spelled}: {:?}",
            found.writes
        );
    }
}

#[test]
fn a_macro_that_writes_counts_for_the_file_that_uses_it() {
    let defined = r#"macro_rules! drop_where { ($which:literal) => { concat!("UPDATE payment SET payout_owed = NULL WHERE ", $which) }; }"#;
    let found = written_by(&[
        ("adapter/persistence.rs", defined),
        (
            PAYMENTS,
            r#"const ONE: &str = drop_where!("a"); const OTHER: &str = drop_where!("b");"#,
        ),
        (PAYOUTS, r#"const ITS_OWN: &str = drop_where!("c");"#),
    ]);
    assert!(found.unread.is_empty(), "{:?}", found.unread);
    assert_eq!(
        crossings(&found),
        [(
            PAYMENTS.to_owned(),
            "payment".to_owned(),
            BTreeSet::from([
                "UPDATE payment SET payout_owed = NULL WHERE a".to_owned(),
                "UPDATE payment SET payout_owed = NULL WHERE b".to_owned(),
            ])
        )]
    );
}

#[test]
fn the_same_statement_written_twice_crosses_twice() {
    let once = r#"sqlx::query("DELETE FROM refund")"#;
    let found = written_by(&[(PAYOUTS, &format!("{once}; {once}"))]);
    let crossing = crossings(&found);
    assert_eq!(crossing.len(), 2);
    assert_eq!(without(&crossing, &crossing[..1]).len(), 1);
    assert_eq!(without(&crossing[..1], &crossing).len(), 0);
}

#[test]
fn what_a_boundary_owns_and_what_only_reads_or_locks_crosses_nothing() {
    for (file, source, writes) in [
        (
            PAYMENTS,
            r#"sqlx::query("UPDATE payment SET payment_status = $2, approved_at = CASE WHEN $2 = 'PAID' THEN now() END WHERE payment_status = 'REQUESTED'")"#,
            1,
        ),
        (
            PAYOUTS,
            r#"sqlx::query("UPDATE payment SET settlement_hold = CASE WHEN settlement_hold IS DISTINCT FROM $1 THEN $1 END, settlement_held_at = now() FROM refund")"#,
            1,
        ),
        (
            BATCHES,
            r#"sqlx::query("INSERT INTO payout_preparation AS kept (payment_id) SELECT 1 ON CONFLICT (payment_id) DO UPDATE SET batch_source = 'QUOTE'")"#,
            1,
        ),
        (
            PAYOUTS,
            r#"sqlx::query("SELECT 1 FROM payment FOR UPDATE OF payment SKIP LOCKED")"#,
            0,
        ),
        (
            PAYOUTS,
            r#"sqlx::query("SELECT 1 FROM refund WHERE reason = 'UPDATE refund SET memo = NULL' FOR NO KEY UPDATE")"#,
            0,
        ),
        (
            PAYOUTS,
            r#"sqlx::query(sqlx::AssertSqlSafe(format!("SELECT {COLUMNS} FROM payment WHERE {STILL_OPEN_2}")))"#,
            0,
        ),
        (
            PAYOUTS,
            r#"macro_rules! point { ($name:ident) => { stop($name) }; ($name:literal) => {}; } point!("a word");"#,
            0,
        ),
        (
            "domain.rs",
            r#"const SAID: &str = "a copy of the report from the day";"#,
            0,
        ),
        (
            "domain.rs",
            r#"fn of<'a>(quote: char) -> bool { quote == '"' } const SAID: &str = "the payout is updated later";"#,
            0,
        ),
    ] {
        let found = written_by(&[(file, source)]);
        assert!(found.unread.is_empty(), "{source}: {:?}", found.unread);
        assert_eq!(found.writes.len(), writes, "{source}: {:?}", found.writes);
        assert!(crossings(&found).is_empty(), "{source}");
    }
}

#[test]
fn a_write_that_cannot_be_read_whole_is_reported_and_not_passed_over() {
    for source in [
        r#"query.push("UPDATE ")"#,
        r#"query.push("insert into ")"#,
        r#"query.push("DELETE FROM ")"#,
        r#"query.push("UPDATE payment SET ")"#,
        r#"query.push("UPDATE payment SET sweep_attempts = 1, ")"#,
        r#"query.push("UPDATE payment SET sweep_attempts = ")"#,
        r#"format!("UPDATE {table} SET sweep_attempts = 1")"#,
        r#"format!("UPDATE payment{old} SET sweep_attempts = 1")"#,
        r#"format!("UPDATE payment SET {column} = 1")"#,
        r#"format!("UPDATE payment SET sweep_attempts = 1{more} WHERE payment_id = 1")"#,
        r#"format!("UPDATE payment SET sweep_attempts = 1 {more}")"#,
        r#"concat!("UPDATE ", env!("TABLE"), " SET sweep_attempts = 1")"#,
        r#""INSERT INTO payment VALUES (1)""#,
        r#""INSERT INTO payment SELECT * FROM payment""#,
        r#""INSERT INTO payment ({columns}) VALUES (1)""#,
        r#""TRUNCATE ""#,
        r#""TRUNCATE payment CASCADE""#,
        r#""TRUNCATE TABLE payment_sweep, payment RESTART IDENTITY CASCADE""#,
        r#"sqlx::query(concat!(include_str!("one.sql")))"#,
        r#"sqlx::query(concat!("SELECT 1; ", include_str!("one.sql")))"#,
        r#"sqlx::query(concat!("SELECT 1; ", stringify!(more)))"#,
        r#""MERGE INTO ""#,
        r#""MERGE INTO payment USING given ON true WHEN MATCHED THEN UPDATE SET payout_owed = 1""#,
        r#""MERGE INTO payment USING given ON true WHEN MATCHED THEN DELETE""#,
        r#""MERGE INTO payment USING given ON true WHEN NOT MATCHED THEN INSERT (payout_owed) VALUES (1)""#,
        r#"query.push(" WHEN MATCHED THEN UPDATE SET payout_owed = 1")"#,
        r#"query.push(" WHEN MATCHED THEN DELETE")"#,
        r#""ALTER TABLE payment ADD COLUMN colour text""#,
        r#""DROP TABLE payment""#,
        r#"connection.copy_in_raw("COPY refund (refund_id) FROM STDIN")"#,
        r#"connection.copy_in_raw("COPY payment FROM STDIN")"#,
        r#"connection.copy_in_raw("COPY payment (payment_id, payout_owed) FROM STDIN")"#,
        r#"connection.copy_in_raw(concat!("COPY pay", "ment FROM STDIN"))"#,
        r#"format!("COPY {table} FROM STDIN")"#,
        r#"format!("COPY payment ({columns}) FROM STDIN")"#,
        r#"sqlx::query(sqlx::AssertSqlSafe(statement))"#,
        r#"sqlx::query(sqlx::AssertSqlSafe(format!("{statement}")))"#,
        r#"sqlx::query(sqlx::AssertSqlSafe(format!("{}", statement)))"#,
        r#"sqlx::query(sqlx::AssertSqlSafe(format!("{STATEMENT}", STATEMENT = statement)))"#,
        r#"sqlx::query(sqlx::AssertSqlSafe(format!("SELECT 1 {more}")))"#,
        r#"sqlx::query(sqlx::AssertSqlSafe(format!("SELECT 1 {{ {more}")))"#,
        r#"macro_rules! pick { ($column:ident) => { "SELECT 1" }; ($column:literal) => { concat!("SELECT ", $column) }; }"#,
        r#"macro_rules! pick { ($column:ident) => { "SELECT 1" }; } macro_rules! pick { ($column:literal) => { concat!("SELECT ", $column) }; }"#,
        r#"use sqlx::AssertSqlSafe as Safe;"#,
        r#"sqlx::QueryBuilder::new("SELECT 1")"#,
        r#"sqlx::query_file!("one.sql")"#,
        r#"sqlx::query(include_str!("one.sql"))"#,
    ] {
        let found = written_by(&[(PAYMENTS, source)]);
        assert!(!found.unread.is_empty(), "{source}: {:?}", found.writes);
        assert!(
            found
                .unread
                .iter()
                .all(|unread| unread.starts_with(PAYMENTS)),
            "{:?}",
            found.unread
        );
    }
}

#[test]
fn the_tables_are_what_the_migrations_leave() {
    let read = |migrations: &[&str]| {
        tables_left_by(
            &migrations
                .iter()
                .map(|text| ("0001_one.sql".to_owned(), (*text).to_owned()))
                .collect::<Vec<_>>(),
        )
    };
    let left = read(&[
        "create table if not exists kept (kept_id bigint, amount numeric(10, 2), primary key (kept_id), constraint positive check (amount > 0)); CREATE TABLE gone (a int); CREATE TABLE also_gone (a int);",
        "ALTER TABLE kept ADD COLUMN one text DEFAULT 'a, b', ADD two text, ADD CONSTRAINT said CHECK (one IN ('a', 'b')); DROP TABLE IF EXISTS gone, also_gone;",
        "ALTER TABLE kept DROP COLUMN two; ALTER TABLE kept RENAME COLUMN one TO first; ALTER TABLE kept RENAME TO named;",
        "DO $$ BEGIN CREATE TABLE in_a_block (b int); END $$; -- CREATE TABLE never (c int);",
    ])
    .unwrap();
    assert_eq!(
        left,
        Tables::from([
            (
                "named".to_owned(),
                vec![
                    "kept_id".to_owned(),
                    "amount".to_owned(),
                    "first".to_owned()
                ]
            ),
            ("in_a_block".to_owned(), vec!["b".to_owned()]),
        ])
    );
    for unread in [
        "CREATE TABLE copied AS SELECT 1",
        "CREATE TABLE a (b int); ALTER TABLE a INHERIT c",
        "DO $$ BEGIN EXECUTE 'CREATE TABLE hidden (a int)'; END $$",
    ] {
        assert!(read(&[unread]).is_err(), "{unread}");
    }
}
