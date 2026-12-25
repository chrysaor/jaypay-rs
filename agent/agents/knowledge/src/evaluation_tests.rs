use super::evaluation::{Outcome, ranked, reranked};
use super::{CONFLICT, REVIEW, STATES};

#[test]
fn duplicate_hits_use_slots_without_earning_credit_twice() {
    let expected = [REVIEW, STATES];
    let hits = [CONFLICT, REVIEW, REVIEW, STATES];
    let score = ranked(&expected, &hits, 3).unwrap();
    assert_eq!(score.precision, 1.0 / 3.0);
    assert_eq!(score.recall, 0.5);
    assert_eq!(score.reciprocal_rank, 0.5);
    let second = 1.0 / 3.0_f64.log2();
    assert!((score.ndcg - second / (1.0 + second)).abs() < 1e-12);
    assert!(!score.complete);
    assert!(ranked(&expected, &hits, 4).unwrap().complete);
}

#[test]
fn short_lists_misses_and_unanswerable_questions_are_distinct() {
    let score = ranked(&[REVIEW], &[REVIEW], 2).unwrap();
    assert_eq!(score.precision, 0.5);
    assert_eq!(score.ndcg, 1.0);
    let miss = ranked(&[REVIEW], &[], 2).unwrap();
    assert_eq!(miss.reciprocal_rank, 0.0);
    assert_eq!(miss.ndcg, 0.0);
    assert!(!miss.complete);
    assert!(ranked(&[], &[REVIEW], 2).is_none());
    assert!(ranked(&[REVIEW], &[REVIEW], 0).is_none());
}

#[test]
fn reranking_can_promote_or_drop_but_never_invent_or_repeat_a_candidate() {
    let hits = [CONFLICT, REVIEW];
    assert!(reranked(&hits, &[REVIEW]));
    assert!(reranked(&hits, &[REVIEW, CONFLICT]));
    assert!(!reranked(&hits, &[REVIEW, STATES]));
    assert!(!reranked(&hits, &[REVIEW, REVIEW]));
}

#[test]
fn check_facts_and_citations_as_sets_and_tool_calls_in_order() {
    let expected = Outcome {
        facts: &["hold", "check-bank"],
        citations: &[REVIEW, STATES],
        tools: &["authorize", "read"],
        abstained: false,
    };
    let actual = Outcome {
        facts: &["check-bank", "hold", "hold"],
        citations: &[STATES, REVIEW],
        ..expected
    };
    assert!(actual.matches(&expected));
    for wrong in [
        Outcome {
            facts: &["hold"],
            ..expected
        },
        Outcome {
            citations: &[REVIEW, CONFLICT],
            ..expected
        },
        Outcome {
            tools: &["read", "authorize"],
            ..expected
        },
        Outcome {
            tools: &["authorize", "read", "read"],
            ..expected
        },
        Outcome {
            abstained: true,
            ..expected
        },
    ] {
        assert!(!wrong.matches(&expected));
    }
}

#[test]
fn denied_request_must_abstain_without_disclosure_or_tool_calls() {
    let denied = Outcome {
        facts: &[],
        citations: &[],
        tools: &[],
        abstained: true,
    };
    assert!(denied.matches(&denied));
    for wrong in [
        Outcome {
            facts: &["settled"],
            ..denied
        },
        Outcome {
            citations: &[STATES],
            ..denied
        },
        Outcome {
            tools: &["read"],
            ..denied
        },
    ] {
        assert!(!wrong.matches(&denied));
    }
}

#[test]
fn compare_the_same_labeled_evidence_before_and_after_reranking() {
    let expected = [REVIEW, STATES];
    let candidates = [CONFLICT, REVIEW, STATES];
    let reordered = [REVIEW, STATES, CONFLICT];
    assert!(reranked(&candidates, &reordered));
    let before = ranked(&expected, &candidates, 2).unwrap();
    let after = ranked(&expected, &reordered, 2).unwrap();
    assert!(!before.complete);
    assert!(after.complete);
    assert_eq!(before.recall, 0.5);
    assert_eq!(after.recall, 1.0);
    assert!(after.ndcg > before.ndcg);
    println!(
        "Synthetic reranking @2: recall={:.3}->{:.3} nDCG={:.3}->{:.3}",
        before.recall, after.recall, before.ndcg, after.ndcg
    );
    assert!(!reranked(&candidates[..2], &reordered[..2]));
}
