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
