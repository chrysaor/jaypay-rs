use std::collections::HashSet;
use std::path::Path;

#[path = "../examples/support/ranking.rs"]
mod ranking;

#[test]
fn each_manual_section_has_three_distinct_questions_per_language() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs");
    for lang in ["en", "ja", "ko"] {
        let mut expected = HashSet::new();
        let mut corpus = String::new();
        for role in ["customer", "merchant", "operator"] {
            let chapter =
                std::fs::read_to_string(root.join(format!("manual/{role}.{lang}.md"))).unwrap();
            corpus.push_str(&chapter.to_lowercase());
            for section in chapter.split("\n## ").skip(1) {
                assert!(expected.insert(section.split_once(" | ").unwrap().0.to_owned()));
            }
        }
        let cases =
            std::fs::read_to_string(root.join(format!("evaluation/questions/manual.{lang}.md")))
                .unwrap();
        let mut questions = HashSet::new();
        for line in cases.lines().filter(|s| s.starts_with("| ")).skip(2) {
            let fields: Vec<_> = line.split('|').map(str::trim).collect();
            assert_eq!(fields.len(), 6);
            assert!(
                expected.remove(fields[1]),
                "unknown or repeated ID {}",
                fields[1]
            );
            for q in &fields[2..5] {
                assert!(!corpus.contains(&q.to_lowercase()), "copied question {q}");
                assert!(
                    !q.is_empty() && questions.insert(q.to_lowercase()),
                    "{lang} {q}"
                );
            }
        }
        let routes: Vec<_> = cases
            .lines()
            .filter_map(|line| line.strip_prefix("- `"))
            .map(|s| s.split_once("` ").unwrap())
            .collect();
        assert_eq!(
            routes.iter().map(|r| r.0).collect::<Vec<_>>(),
            ["abstain", "authorized-lookup", "deny"]
        );
        for (_, q) in routes {
            assert!(!q.is_empty() && questions.insert(q.to_lowercase()));
        }
        assert!(expected.is_empty(), "{lang} missing {expected:?}");
    }
}

#[test]
fn a_section_gets_one_slot_using_its_best_chunk_and_ties_are_stable() {
    let hits = ranking::sections(
        &[1., 0.],
        &[
            ("b", vec![0., 1.]),
            ("a", vec![0., 1.]),
            ("b", vec![1., 0.]),
            ("c", vec![1., 0.]),
        ],
    );
    assert_eq!(hits, [("b", 1.), ("c", 1.), ("a", 0.)]);
    let mut report = ranking::Report::default();
    for rank in [1, 4, 6] {
        report.add(rank);
    }
    assert_eq!(report.r3, 1);
    assert_eq!(report.r5, 2);
    assert!((report.rr - (1.0 + 0.25 + 1.0 / 6.0)).abs() < 1e-10);
}

#[test]
fn invalid_or_incompatible_vectors_are_rejected() {
    for s in ["", "0 0", "NaN 0", "inf 0", "1 0 0", "0.4 0"] {
        assert!(ranking::vector(s, 2).is_err());
    }
    assert_eq!(ranking::vector("0.6 0.8", 2).unwrap(), [0.6, 0.8]);
}

#[test]
fn a_section_batch_must_have_all_its_chunks() {
    assert!(ranking::batch("2:1 0", 2).is_err());
    assert!(ranking::batch("1:1 0;1 0", 2).is_err());
    assert_eq!(ranking::batch("2:1 0;0 1", 2).unwrap().len(), 2);
}
