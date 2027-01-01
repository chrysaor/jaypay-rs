use super::{
    LimitAsked,
    LimitRefused::{AboveOnePerson, AboveTheTotal, ChangedMeanwhile, NotChanged},
    LimitsNow,
};

const NOW: LimitsNow = LimitsNow {
    own: Some(500),
    largest_by_one_person: 1_000,
    smaller_total: 2_000,
};

const ON_THE_DEFAULT: LimitsNow = LimitsNow { own: None, ..NOW };

fn asked(own: Option<i64>, seen: Option<i64>) -> LimitAsked {
    LimitAsked { own, seen }
}

#[test]
fn one_person_sets_a_limit_up_to_the_most_one_person_may_set() {
    assert_eq!(asked(Some(1), Some(500)).judged(NOW), Ok(()));
    assert_eq!(asked(Some(1_000), Some(500)).judged(NOW), Ok(()));
    assert_eq!(
        asked(Some(1_001), Some(500)).judged(NOW),
        Err(AboveOnePerson)
    );
    assert_eq!(asked(Some(1_000), None).judged(ON_THE_DEFAULT), Ok(()));
}

#[test]
fn one_person_sets_nothing_while_the_most_one_person_may_set_is_zero() {
    let nothing = LimitsNow {
        largest_by_one_person: 0,
        ..NOW
    };
    for maximum in [1, 499, 501, 2_000] {
        assert_eq!(
            asked(Some(maximum), Some(500)).judged(nothing),
            Err(AboveOnePerson),
            "{maximum}"
        );
    }
    assert_eq!(asked(None, Some(500)).judged(nothing), Ok(()));
}

#[test]
fn a_limit_above_the_smaller_total_is_refused_also_below_the_most_of_one_person() {
    let small_total = LimitsNow {
        smaller_total: 800,
        ..NOW
    };
    assert_eq!(asked(Some(800), Some(500)).judged(small_total), Ok(()));
    assert_eq!(
        asked(Some(801), Some(500)).judged(small_total),
        Err(AboveTheTotal)
    );
    assert_eq!(
        asked(Some(1_001), Some(500)).judged(small_total),
        Err(AboveOnePerson)
    );
}

#[test]
fn a_change_of_a_value_the_page_did_not_show_is_refused_before_anything_else() {
    assert_eq!(
        asked(Some(700), Some(400)).judged(NOW),
        Err(ChangedMeanwhile)
    );
    assert_eq!(asked(Some(700), None).judged(NOW), Err(ChangedMeanwhile));
    assert_eq!(
        asked(Some(700), Some(500)).judged(ON_THE_DEFAULT),
        Err(ChangedMeanwhile)
    );
    assert_eq!(asked(None, None).judged(NOW), Err(ChangedMeanwhile));
    assert_eq!(
        asked(Some(5_000), Some(400)).judged(NOW),
        Err(ChangedMeanwhile)
    );
}

#[test]
fn a_change_to_the_value_that_is_there_is_refused() {
    assert_eq!(asked(Some(500), Some(500)).judged(NOW), Err(NotChanged));
    assert_eq!(asked(None, None).judged(ON_THE_DEFAULT), Err(NotChanged));
}

#[test]
fn a_limit_goes_back_to_the_default_whatever_the_other_limits_are() {
    let above_everything = LimitsNow {
        own: Some(9_000),
        largest_by_one_person: 0,
        smaller_total: 0,
    };
    assert_eq!(asked(None, Some(9_000)).judged(above_everything), Ok(()));
}

#[test]
fn a_limit_above_the_most_of_one_person_may_be_lowered_by_one_person() {
    let set_by_two = LimitsNow {
        own: Some(5_000),
        largest_by_one_person: 1_000,
        smaller_total: 9_000,
    };
    assert_eq!(asked(Some(1_000), Some(5_000)).judged(set_by_two), Ok(()));
    assert_eq!(
        asked(Some(4_999), Some(5_000)).judged(set_by_two),
        Err(AboveOnePerson)
    );
}
