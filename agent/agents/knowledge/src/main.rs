use std::io::{self, BufRead};

const RUNBOOK: &str = include_str!("../../../../docs/runbooks/wallet-top-ups.md");
const FLOW: &str = include_str!("../../../../docs/flow-states.md");
const REVIEW: &str = "docs/runbooks/wallet-top-ups.md#a-top-up-waits-for-a-person";
const CONFLICT: &str =
    "docs/runbooks/wallet-top-ups.md#the-answers-of-the-bank-about-a-refund-conflict";
const PENDING: &str = "docs/runbooks/wallet-top-ups.md#an-action-on-a-review-was-not-finished";
const STATES: &str = "docs/flow-states.md#review-of-a-top-up-of-wallet-service";

fn section<'a>(document: &'a str, heading: &str) -> &'a str {
    let mut matches = document.match_indices(heading).filter(|(i, _)| {
        (*i == 0 || document[..*i].ends_with('\n'))
            && document[*i + heading.len()..].starts_with('\n')
    });
    let (start, _) = matches.next().expect("missing source heading");
    assert!(matches.next().is_none(), "duplicate source heading");
    let body = &document[start + heading.len()..];
    let body = body.split_once("\n#").map_or(body, |(before, _)| before);
    assert!(!body.trim().is_empty(), "empty source section");
    body
}

fn sources() -> [(&'static str, &'static str); 4] {
    [
        (REVIEW, section(RUNBOOK, "## A top-up waits for a person")),
        (
            CONFLICT,
            section(
                RUNBOOK,
                "## The answers of the bank about a refund conflict",
            ),
        ),
        (
            PENDING,
            section(RUNBOOK, "## An action on a review was not finished"),
        ),
        (
            STATES,
            section(FLOW, "### Review of a top-up of wallet-service"),
        ),
    ]
}

fn search(question: &str) -> Vec<&'static str> {
    let words: Vec<_> = question
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .collect();
    let scoped = words
        .iter()
        .any(|word| word.eq_ignore_ascii_case("refundSafety"));
    let mut hits = Vec::new();
    for (link, body) in sources() {
        let matches = body.split('`').skip(1).step_by(2).any(|code| {
            let specific = code.contains('_')
                || code.starts_with("WalletTopUp")
                || (scoped && code == "UNKNOWN");
            specific && words.iter().any(|word| code.eq_ignore_ascii_case(word))
        });
        if matches {
            hits.push(link);
        }
    }
    hits
}

fn main() -> io::Result<()> {
    if let Some(mode) = std::env::args_os().nth(1) {
        if mode == "manual" {
            return manual::run();
        }
        if mode == "review" {
            return review::run();
        }
        return Err(io::Error::other("unknown mode"));
    }
    for line in io::stdin().lock().lines() {
        let sources = search(&line.expect("read a synthetic question"));
        if sources.is_empty() {
            println!("No exact match");
        } else {
            println!("{}", sources.join(" "));
        }
    }
    Ok(())
}

#[cfg(test)]
mod evaluation;
#[cfg(test)]
mod evaluation_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_needs_the_procedure_and_the_state_table() {
        assert_eq!(search("wallet refundSafety UNKNOWN"), vec![REVIEW, STATES]);
        assert!(search("UNKNOWN").is_empty());
    }

    #[test]
    fn ascii_codes_can_touch_non_ascii_letters() {
        assert_eq!(search("refundSafetyα UNKNOWNβ"), vec![REVIEW, STATES]);
        assert!(search("REFUND_NOT_SETTLED_EXTRA").is_empty());
    }

    #[test]
    fn a_conflict_has_its_own_procedure() {
        assert_eq!(search("REFUND_EVIDENCE_CONFLICTS"), vec![CONFLICT, STATES]);
    }
}

#[cfg(test)]
mod baseline {
    use super::*;

    #[test]
    fn section_stops_before_the_next_heading() {
        assert_eq!(
            section("## One\nfirst\n## Two\nsecond", "## One").trim(),
            "first"
        );
    }

    #[test]
    #[should_panic(expected = "duplicate source heading")]
    fn duplicate_heading_is_ambiguous() {
        section("## One\nfirst\n## One\nsecond", "## One");
    }

    #[test]
    fn coverage_and_extra_sources_are_independent() {
        assert_eq!(source_errors(&[REVIEW, STATES], &[REVIEW]), (0, 1));
        assert_eq!(source_errors(&[CONFLICT], &[REVIEW, STATES]), (2, 1));
        assert_eq!(source_errors(&[STATES, REVIEW], &[REVIEW, STATES]), (0, 0));
        assert_eq!(source_errors(&[], &[REVIEW, STATES]), (2, 0));
    }

    fn source_errors(hits: &[&str], expected: &[&str]) -> (usize, usize) {
        let missing = expected.iter().filter(|path| !hits.contains(path)).count();
        let extra = hits.iter().filter(|path| !expected.contains(path)).count();
        (missing, extra)
    }

    #[test]
    fn report_source_coverage_and_false_matches() {
        let codes: &[(&str, &[&str])] = &[
            (
                "Can I settle a wallet review with refundSafety UNKNOWN?",
                &[REVIEW, STATES],
            ),
            ("Why does the wallet return REFUND_NOT_SETTLED?", &[STATES]),
            ("What does WalletTopUpWaitsForAPerson mean?", &[REVIEW]),
            (
                "How do we handle REFUND_EVIDENCE_CONFLICTS?",
                &[CONFLICT, STATES],
            ),
            (
                "Where do I investigate WalletTopUpRefundEvidenceConflicts?",
                &[CONFLICT, STATES],
            ),
            ("What does REVIEW_ACTION_NOT_FINISHED block?", &[PENDING]),
            (
                "What does WalletTopUpReviewActionNotFinished mean?",
                &[PENDING, STATES],
            ),
            (
                "What if the wallet says ROLLBACK_COMPLETED?",
                &[REVIEW, STATES],
            ),
            ("How do I interpret terminal_no_refund?", &[REVIEW, STATES]),
            ("When is refundSafety NEVER_REQUESTED?", &[REVIEW, STATES]),
            (
                "Why did the wallet return REFUND_NOT_RELEASED?",
                &[REVIEW, STATES],
            ),
            ("How do I investigate LEDGER_REFUSED?", &[REVIEW]),
        ];
        let paraphrases: &[(&str, &[&str])] = &[
            (
                "Can I resolve a review if the refund is uncertain?",
                &[REVIEW, STATES],
            ),
            (
                "The bank gave contradictory answers about a refund. What now?",
                &[CONFLICT, STATES],
            ),
            (
                "A review was interrupted after its lease expired. What now?",
                &[PENDING],
            ),
        ];
        let negatives: &[(&str, &[&str])] = &[
            ("What does UNKNOWN mean?", &[]),
            ("Was my payment refunded yesterday?", &[]),
            ("Refund the payment now.", &[]),
            ("What is the exchange rate?", &[]),
            ("What is NOT_REFUND_NOT_SETTLED?", &[]),
        ];
        let mut scores = Vec::new();
        let mut covered = 0;
        let mut exact = 0;
        let mut abstained = 0;
        let mut missing_sources = 0;
        let mut extra_sources = 0;
        let questions = codes.iter().chain(paraphrases).chain(negatives);
        for (index, (question, expected)) in questions.enumerate() {
            let hits = search(question);
            if expected.is_empty() {
                assert!(hits.is_empty(), "unexpected match on case {}", index + 1);
                abstained += 1;
            } else {
                let score = evaluation::ranked(expected, &hits, 2).unwrap();
                println!(
                    "Case {} @2: precision={:.3} recall={:.3} RR={:.3} nDCG={:.3} complete={}",
                    index + 1,
                    score.precision,
                    score.recall,
                    score.reciprocal_rank,
                    score.ndcg,
                    score.complete
                );
                if index < codes.len() {
                    assert!(
                        score.complete,
                        "missing top-two evidence on case {}",
                        index + 1
                    );
                }
                scores.push(score);
                let (missing, extra) = source_errors(&hits, expected);
                missing_sources += missing;
                extra_sources += extra;
                if missing == 0 {
                    covered += 1;
                }
                if missing == 0 && extra == 0 {
                    exact += 1;
                } else {
                    println!("Case {}: {missing} missing, {extra} extra.", index + 1);
                }
            }
        }
        assert_eq!(abstained, negatives.len());
        let positive = codes.len() + paraphrases.len();
        println!(
            "All required sections: {covered}/{positive}. Exact source sets: {exact}/{positive}. No match on negative cases: {abstained}."
        );
        println!("Positive cases: {missing_sources} missing and {extra_sources} extra sources.");
        assert_eq!(scores.len(), positive);
        let mean = |metric: fn(&evaluation::Score) -> f64| {
            scores.iter().map(metric).sum::<f64>() / positive as f64
        };
        let complete = scores.iter().filter(|s| s.complete).count();
        println!(
            "Source order @2 (n={positive}): precision={:.3} recall={:.3} MRR={:.3} nDCG={:.3} complete={complete}/{positive}",
            mean(|s| s.precision),
            mean(|s| s.recall),
            mean(|s| s.reciprocal_rank),
            mean(|s| s.ndcg)
        );
        assert!(covered >= 12);
    }
}

#[cfg(test)]
const GUIDES: [&str; 3] = [
    include_str!("../../../docs/guides/wallet-review.en.md"),
    include_str!("../../../docs/guides/wallet-review.ja.md"),
    include_str!("../../../docs/guides/wallet-review.ko.md"),
];

#[cfg(test)]
fn examples(guide: &str) -> &str {
    guide
        .split_once("```text\n")
        .unwrap()
        .1
        .split_once("\n```")
        .unwrap()
        .0
}

#[test]
fn translated_examples_find_the_same_sources() {
    for guide in GUIDES {
        let results: Vec<_> = examples(guide).lines().map(search).collect();
        assert_eq!(
            results,
            [vec![REVIEW, STATES], vec![], vec![CONFLICT, STATES]]
        );
    }
}

mod manual;
mod review;
