use std::fs;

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
        "domain/ledger_check.rs",
        "domain/payout_day.rs",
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
    for line in ["application.rs", "application/webhooks.rs"]
        .iter()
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

#[test]
fn nothing_but_the_check_and_its_list_reads_what_the_check_of_the_payments_or_its_schedule_keeps() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    sources_under(&root, &mut files);
    assert!(files.len() > 20, "{files:?}");
    let the_payout_lists_itself = "\"INSERT INTO payment_ledger_late_payout (payment_id) VALUES ($1) ON CONFLICT DO NOTHING\",";
    let the_payouts_of_a_batch_list_themselves =
        "INSERT INTO payment_ledger_late_payout (payment_id) SELECT payment_id FROM quoted \\";
    let mut naming = Vec::new();
    for path in files {
        let file = path
            .strip_prefix(&root)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        if file.starts_with("adapter/ledger_pass") || file == "adapter/ledger_findings.rs" {
            continue;
        }
        for line in fs::read_to_string(&path).unwrap().lines() {
            if line.contains("payment_ledger_") || line.contains("scheduled_job") {
                naming.push(format!("{file}: {}", line.trim()));
            }
        }
    }
    naming.sort();
    assert_eq!(
        naming,
        [
            format!("adapter/persistence.rs: {the_payout_lists_itself}"),
            format!("adapter/persistence/batches.rs: {the_payouts_of_a_batch_list_themselves}"),
        ]
    );
}
