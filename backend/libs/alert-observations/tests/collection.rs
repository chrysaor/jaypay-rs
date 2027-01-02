use jaypay_alert_observations::{Collector, Coverage, Reply, State};

fn reply(source: &str, at: u64, state: State) -> Reply<'_> {
    Reply {
        source,
        evaluated_at: at,
        state,
        coverage: Coverage::Complete,
    }
}

fn open() -> Collector<'static> {
    let mut collector = Collector::new(&["east", "west"], 30).unwrap();
    collector.collect(
        100,
        &[
            reply("west", 100, State::Firing),
            reply("east", 100, State::Firing),
        ],
        100,
    );
    collector
}

#[test]
fn reject_an_ambiguous_inventory_or_invalid_interval() {
    for sources in [&[][..], &[""], &[" east"], &["east", "east"]] {
        assert!(Collector::new(sources, 30).is_none());
    }
    for interval in [0, u64::MAX] {
        assert!(Collector::new(&["east"], interval).is_none());
    }
}

#[test]
fn only_a_complete_matching_evaluation_can_resolve_an_episode() {
    let east = reply("east", 130, State::Clear);
    let west = reply("west", 130, State::Clear);
    for other in [
        east,
        reply("unknown", 130, State::Clear),
        reply("west", 100, State::Clear),
        reply("west", 160, State::Clear),
        Reply {
            coverage: Coverage::Incomplete,
            ..west
        },
    ] {
        let mut collector = open();
        collector.collect(130, &[east, other], 130);
        let gap = collector.view(130);
        assert!(gap.unknown);
        assert_eq!(gap.last_success, Some(100));
        assert_eq!(gap.opened_at, Some(100));
        collector.collect(
            160,
            &[
                reply("west", 160, State::Clear),
                reply("east", 160, State::Clear),
            ],
            160,
        );
        assert_eq!(collector.view(160).opened_at, None);
        assert!(!collector.view(160).unknown);
    }
}

#[test]
fn a_failed_poll_and_a_late_retry_cannot_turn_the_page_green() {
    let mut collector = open();
    collector.collect(130, &[], 130);
    collector.collect(
        100,
        &[
            reply("east", 100, State::Clear),
            reply("west", 100, State::Clear),
        ],
        145,
    );
    assert!(collector.view(145).unknown);
    assert_eq!(collector.view(145).opened_at, Some(100));
}

#[test]
fn a_foreign_source_cannot_supply_evidence_but_a_known_firing_survives_a_gap() {
    let mut collector = Collector::new(&["east", "west"], 30).unwrap();
    collector.collect(100, &[reply("foreign", 100, State::Firing)], 100);
    assert!(collector.view(100).unknown);
    assert_eq!(collector.view(100).opened_at, None);
    collector.collect(
        130,
        &[Reply {
            coverage: Coverage::Incomplete,
            ..reply("east", 130, State::Firing)
        }],
        130,
    );
    assert_eq!(collector.view(130).opened_at, Some(130));
    assert!(collector.view(130).unknown);
}

#[test]
fn repeated_polls_use_the_source_time_for_freshness() {
    let mut collector = open();
    collector.collect(
        100,
        &[
            reply("east", 100, State::Firing),
            reply("west", 100, State::Firing),
        ],
        145,
    );
    assert!(!collector.view(160).unknown);
    assert!(collector.view(161).unknown);
}

#[test]
fn an_extra_reply_or_incomplete_target_coverage_prevents_a_clean_round() {
    let mut collector = open();
    collector.collect(
        130,
        &[
            reply("east", 130, State::Clear),
            reply("west", 130, State::Clear),
            reply("foreign", 130, State::Clear),
        ],
        130,
    );
    assert!(collector.view(130).unknown);
    assert_eq!(collector.view(130).opened_at, Some(100));
    let mut first = Collector::new(&["east", "west"], 30).unwrap();
    first.collect(
        160,
        &[
            reply("west", 160, State::Firing),
            Reply {
                coverage: Coverage::Incomplete,
                ..reply("east", 160, State::Firing)
            },
        ],
        160,
    );
    let view = first.view(160);
    assert!(view.unknown);
    assert_eq!(view.opened_at, Some(160));
    assert_eq!(view.last_success, None);
}
