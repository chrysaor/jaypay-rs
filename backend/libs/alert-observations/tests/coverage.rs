use jaypay_alert_observations::{
    Series, State,
    State::{Clear, Firing},
};

fn collect(series: &mut Series, at: u64, replies: &[(usize, State)]) {
    series.observe_round(at, replies, at, 30);
}

#[test]
fn matching_counts_cannot_hide_a_missing_replica() {
    for replies in [[(0, Clear), (0, Clear)], [(0, Clear), (2, Clear)]] {
        let mut series = Series::new(2);
        collect(&mut series, 100, &[(0, Firing), (1, Firing)]);
        collect(&mut series, 130, &replies);
        let gap = series.view(130, 30);
        assert_eq!(gap.opened_at, Some(100));
        assert!(gap.unknown);
        assert_eq!(gap.last_success, Some(100));
        collect(&mut series, 160, &[(1, Clear), (0, Clear)]);
        assert_eq!(series.view(160, 30).opened_at, None);
        assert!(!series.view(160, 30).unknown);
    }
}

#[test]
fn an_unconfigured_slot_cannot_create_an_episode() {
    let mut series = Series::new(2);
    collect(&mut series, 100, &[(0, Clear), (usize::MAX, Firing)]);
    let view = series.view(100, 30);
    assert_eq!(view.opened_at, None);
    assert!(view.unknown);
    assert_eq!(view.last_success, None);
}

#[test]
fn keep_evidence_from_a_known_slot_even_if_coverage_is_invalid() {
    for replies in [[(1, Firing), (1, Clear)], [(2, Clear), (0, Firing)]] {
        let mut series = Series::new(2);
        collect(&mut series, 100, &replies);
        let view = series.view(100, 30);
        assert_eq!(view.opened_at, Some(100));
        assert!(view.unknown);
        assert_eq!(view.last_success, None);
    }
}
