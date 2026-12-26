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
    for file in ["domain.rs", "domain/ledger_check.rs"] {
        for line in uses(&source(file)) {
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
                assert!(!line.contains(outside), "{file}: {line}");
            }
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

fn sources(directory: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for entry in fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        let name = path.to_str().unwrap().to_owned();
        if path.is_dir() {
            found.extend(sources(&name));
        } else if name.ends_with(".rs") {
            found.push((name, fs::read_to_string(&path).unwrap()));
        }
    }
    found
}

#[test]
fn the_one_statement_that_stores_a_remittance_also_lists_it_for_the_check_against_the_ledger() {
    const STORES: &str = "INSERT INTO remittance (";
    const LISTS: &str = "INSERT INTO remittance_ledger_to_compare (";
    let storing: Vec<(String, String)> = sources(&format!("{}/src", env!("CARGO_MANIFEST_DIR")))
        .into_iter()
        .filter(|(_, text)| text.contains(STORES))
        .collect();

    let [(file, text)] = storing.as_slice() else {
        panic!(
            "{:?} store a remittance",
            storing.iter().map(|(file, _)| file).collect::<Vec<_>>()
        );
    };
    assert!(file.ends_with("adapter/persistence.rs"), "{file}");
    assert_eq!(text.matches(STORES).count(), 1);
    let stores_at = text.find(STORES).unwrap();
    let begins_at = text[..stores_at].rfind('"').unwrap();
    let statement = &text[begins_at..];
    let statement = &statement[..statement.find(".bind(").unwrap()];
    assert!(statement.starts_with("\"WITH stored AS ("), "{statement}");
    assert!(statement.contains(LISTS), "{statement}");
    assert!(
        statement.contains("SELECT remittance_id FROM stored"),
        "{statement}"
    );
}
