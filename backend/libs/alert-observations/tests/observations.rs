use jaypay_alert_observations::{Series, State};

#[test]
fn a_series_starts_unknown_and_pending_is_distinct_from_firing() {
    let mut series = Series::new(1);
    let initial = series.view(100, 30);
    assert!(initial.unknown);
    assert!(!initial.pending);
    assert_eq!(initial.opened_at, None);
    assert_eq!(initial.last_success, None);

    series.observe_round(100, &[(0, State::Pending)], 100, 30);
    let pending = series.view(100, 30);
    assert!(pending.pending);
    assert!(!pending.unknown);
    assert_eq!(pending.opened_at, None);
    assert_eq!(pending.last_success, Some(100));
}

#[test]
fn a_repeated_evaluation_cannot_keep_an_idle_collector_green() {
    let mut series = Series::new(1);
    for _ in 0..3 {
        series.observe_round(100, &[(0, State::Clear)], 100, 30);
    }
    assert!(!series.view(160, 30).unknown);
    let stale = series.view(161, 30);
    assert!(stale.unknown);
    assert_eq!(stale.last_success, Some(100));
    assert!(series.view(121, 10).unknown);
}

#[test]
fn a_gap_and_a_stale_clear_cannot_resolve_a_problem() {
    let mut series = Series::new(1);
    series.observe_round(100, &[(0, State::Firing)], 100, 30);
    series.observe_round(130, &[(0, State::Unknown)], 130, 30);
    for at in [110, 130, 100] {
        series.observe_round(at, &[(0, State::Clear)], 131, 30);
        let gap = series.view(131, 30);
        assert!(gap.unknown);
        assert_eq!(gap.opened_at, Some(100));
        assert_eq!(gap.last_success, Some(100));
    }
    series.observe_round(160, &[(0, State::Firing)], 160, 30);
    let recovered = series.view(160, 30);
    assert!(!recovered.unknown);
    assert_eq!(recovered.opened_at, Some(100));
    assert_eq!(recovered.last_success, Some(160));
    let stale = series.view(221, 30);
    assert!(stale.unknown);
    assert_eq!(stale.opened_at, Some(100));
}

#[test]
fn only_a_later_clear_ends_an_episode_and_recurrence_has_a_new_start() {
    let mut series = Series::new(1);
    for (at, state) in [
        (100, State::Firing),
        (100, State::Clear),
        (90, State::Clear),
        (130, State::Firing),
        (160, State::Pending),
    ] {
        series.observe_round(at, &[(0, state)], at, 30);
        assert_eq!(series.view(160, 30).opened_at, Some(100));
    }
    assert!(series.view(160, 30).pending);
    series.observe_round(190, &[(0, State::Clear)], 190, 30);
    let cleared = series.view(190, 30);
    assert_eq!(cleared.opened_at, None);
    assert!(!cleared.pending);
    assert!(!cleared.unknown);
    series.observe_round(220, &[(0, State::Firing)], 220, 30);
    assert_eq!(series.view(220, 30).opened_at, Some(220));
}

#[test]
fn invalid_clocks_and_intervals_cannot_claim_fresh_coverage() {
    let mut series = Series::new(1);
    series.observe_round(u64::MAX - 5, &[(0, State::Clear)], u64::MAX - 5, 30);
    assert!(series.view(0, 30).unknown);
    assert!(series.view(u64::MAX - 5, 0).unknown);
    assert!(series.view(u64::MAX, u64::MAX).unknown);
    assert!(!series.view(u64::MAX, 30).unknown);
}

#[test]
fn a_bad_clock_cannot_clear_a_firing_or_prevent_a_good_reading() {
    for (at, now, interval) in [(u64::MAX, 130, 30), (110, 171, 30), (130, 130, 0)] {
        let mut series = Series::new(1);
        series.observe_round(100, &[(0, State::Firing)], 100, 30);
        series.observe_round(at, &[(0, State::Clear)], now, interval);
        let view = series.view(now, 30);
        assert!(view.unknown);
        assert_eq!(view.opened_at, Some(100));
        assert_eq!(view.last_success, Some(100));
        series.observe_round(190, &[(0, State::Clear)], 190, 30);
        assert_eq!(series.view(190, 30).opened_at, None);
        assert!(!series.view(190, 30).unknown);
    }
}

#[test]
fn disagreeing_sources_at_one_evaluation_cannot_show_green() {
    let mut series = Series::new(1);
    for state in [State::Clear, State::Firing, State::Clear] {
        series.observe_round(100, &[(0, state)], 100, 30);
    }
    let view = series.view(100, 30);
    assert!(view.unknown);
    assert_eq!(view.opened_at, Some(100));
    assert_eq!(view.last_success, None);
}

#[test]
fn conflicting_clearance_keeps_the_original_episode() {
    let mut series = Series::new(1);
    series.observe_round(70, &[(0, State::Firing)], 70, 30);
    for state in [State::Clear, State::Unknown, State::Clear] {
        series.observe_round(100, &[(0, state)], 100, 30);
    }
    let view = series.view(100, 30);
    assert_eq!(view.opened_at, Some(70));
    assert_eq!(view.last_success, Some(70));
    assert!(view.unknown);
}

#[test]
fn evaluate_replica_slots_together_and_never_clear_on_partial_coverage() {
    for states in [
        &[][..],
        &[(0, State::Clear), (1, State::Unknown)],
        &[(0, State::Unknown), (1, State::Clear)],
        &[(0, State::Clear), (1, State::Firing)],
        &[(0, State::Pending), (1, State::Clear)],
    ] {
        let mut series = Series::new(2);
        series.observe_round(100, &[(0, State::Firing), (1, State::Firing)], 100, 30);
        series.observe_round(130, states, 130, 30);
        let gap = series.view(130, 30);
        assert!(gap.unknown);
        assert_eq!(gap.opened_at, Some(100));
        assert_eq!(gap.last_success, Some(100));
        series.observe_round(160, &[(0, State::Clear), (1, State::Clear)], 160, 30);
        let view = series.view(160, 30);
        assert!(!view.unknown);
        assert_eq!(view.opened_at, None);
    }
}

#[test]
fn an_incomplete_round_cannot_clear_a_firing_without_a_missing_slot() {
    for states in [
        &[(0, State::Clear)][..],
        &[(0, State::Clear), (1, State::Clear), (2, State::Clear)],
    ] {
        let mut series = Series::new(2);
        series.observe_round(100, &[(0, State::Firing), (1, State::Firing)], 100, 30);
        series.observe_round(130, states, 130, 30);
        assert!(series.view(130, 30).unknown);
        assert_eq!(series.view(130, 30).opened_at, Some(100));
        assert_eq!(series.view(130, 30).last_success, Some(100));
    }
    let mut empty = Series::new(0);
    empty.observe_round(100, &[(0, State::Clear)], 100, 30);
    assert!(empty.view(100, 30).unknown);
}
