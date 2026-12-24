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

#[test]
fn the_domain_depends_on_neither_the_application_nor_an_adapter_nor_a_framework() {
    for line in uses(&source("domain.rs")) {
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
            assert!(!line.contains(outside), "domain.rs: {line}");
        }
    }
}

#[test]
fn the_application_depends_on_no_adapter_and_no_framework() {
    for line in uses(&source("application.rs")) {
        for outside in [
            "adapter",
            "axum",
            "reqwest",
            "jaypay_common",
            "serde",
            "sqlx",
        ] {
            assert!(!line.contains(outside), "application.rs: {line}");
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

fn sources(folder: &std::path::Path, found: &mut Vec<(String, String)>) {
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            let text = fs::read_to_string(&path).unwrap();
            found.push((path.display().to_string(), text));
        }
    }
}

#[test]
fn one_file_writes_the_journal_and_no_statement_changes_or_deletes_what_was_posted() {
    let mut files = Vec::new();
    sources(
        std::path::Path::new(&format!("{}/src", env!("CARGO_MANIFEST_DIR"))),
        &mut files,
    );
    assert!(files.len() > 5, "{}", files.len());
    let mut inserts = Vec::new();
    for (file, text) in &files {
        let statements = text
            .replace('\\', " ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase();
        for table in ["ledger_entry", "ledger_line"] {
            for change in [
                "update",
                "update only",
                "delete from",
                "delete from only",
                "truncate",
                "truncate table",
                "truncate only",
            ] {
                let statement = format!("{change} {table}");
                assert!(!statements.contains(&statement), "{file}: {statement}");
            }
            let insert = format!("insert into {table}");
            let file = file.rsplit("/src/").next().unwrap().to_owned();
            inserts.extend(statements.matches(&insert).map(|_| (file.clone(), table)));
        }
    }
    assert_eq!(
        inserts,
        [
            ("adapter/persistence.rs".to_owned(), "ledger_entry"),
            ("adapter/persistence.rs".to_owned(), "ledger_line")
        ]
    );
}

#[test]
fn the_days_of_the_bank_are_shown_without_a_write_or_a_call() {
    let shown = source("adapter/cash_days.rs").to_lowercase();
    for word in [
        "insert into",
        "update ",
        "delete from",
        "truncate",
        "for update",
        "banking",
        "http",
    ] {
        assert!(!shown.contains(word), "adapter/cash_days.rs: {word}");
    }
    assert!(shown.contains("repeatable read read only"));
}

#[test]
fn the_pass_over_the_statements_of_the_bank_only_reads_banking_and_writes_its_own_tables() {
    let reads = source("adapter/banking_statements.rs");
    assert!(reads.contains("Method::GET"));
    for method in ["Method::", ".post", ".put", ".patch", ".delete"] {
        let found = reads.matches(method).count();
        let allowed = usize::from(method == "Method::");
        assert_eq!(found, allowed, "adapter/banking_statements.rs: {method}");
    }
    let pass = [
        "adapter/cash_pass.rs",
        "adapter/cash_pass/days.rs",
        "adapter/cash_pass/entries.rs",
        "adapter/cash_pass/inside.rs",
        "adapter/cash_pass/lines.rs",
        "adapter/cash_pass/pairs.rs",
        "adapter/cash_allocation.rs",
    ]
    .map(source)
    .concat();
    for adapter in ["banking::", "BankingService"] {
        assert!(!pass.contains(adapter), "adapter/cash_pass: {adapter}");
    }
    let statements = pass
        .replace('\\', " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
        .replace("for update", "for a change")
        .replace("do update set", "do change");
    let mut written = Vec::new();
    for change in ["insert into ", "update ", "delete from ", "truncate "] {
        for (at, _) in statements.match_indices(change) {
            let table = statements[at + change.len()..]
                .split([' ', '(', '"'])
                .next()
                .unwrap_or_default();
            written.push((change.trim(), table.to_owned()));
        }
    }
    written.sort();
    written.dedup();
    assert_eq!(
        written,
        [
            ("insert into", "cash_allocation".to_owned()),
            ("insert into", "cash_allocation_bank".to_owned()),
            ("insert into", "cash_bridge_result".to_owned()),
            ("insert into", "cash_genesis".to_owned()),
            ("insert into", "cash_internal_pair".to_owned()),
            ("insert into", "cash_item".to_owned()),
            ("insert into", "cash_statement_pin".to_owned()),
            ("insert into", "cash_statement_taken".to_owned()),
            ("insert into", "expected_cash_movement".to_owned()),
            ("update", "cash_item".to_owned()),
            ("update", "cash_pass".to_owned()),
        ]
    );
}
