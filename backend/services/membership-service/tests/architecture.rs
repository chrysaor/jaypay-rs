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
    for file in ["application.rs", "application/members_of_before.rs"] {
        for line in uses(&source(file)) {
            for outside in [
                "adapter",
                "axum",
                "reqwest",
                "jaypay_common",
                "serde",
                "sqlx",
            ] {
                assert!(!line.contains(outside), "{file}: {line}");
            }
        }
    }
}
