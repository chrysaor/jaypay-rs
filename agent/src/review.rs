use super::{REVIEW, STATES, search};
use Actor::{Author, Reviewer};

enum Actor {
    Author,
    Reviewer,
}

#[derive(PartialEq)]
enum State {
    Draft,
    Approved,
    Withdrawn,
}

#[derive(Clone, Copy)]
struct Hit(u64);

struct Faq {
    revision: u64,
    state: State,
    reader_allowed: bool,
    index: Option<u64>,
}

impl Faq {
    fn draft() -> Self {
        Self {
            revision: 1,
            state: State::Draft,
            reader_allowed: false,
            index: None,
        }
    }

    fn searchable() -> Self {
        let mut faq = Self::draft();
        faq.reader_allowed = true;
        assert!(faq.approve(1, Reviewer));
        assert!(faq.finish(faq.stage().unwrap(), &[REVIEW, STATES], 1));
        faq
    }

    fn edit(&mut self) {
        self.revision += 1;
        self.state = State::Draft;
    }

    fn approve(&mut self, revision: u64, actor: Actor) -> bool {
        if matches!(actor, Author) || revision != self.revision || self.state == State::Withdrawn {
            return false;
        }
        self.state = State::Approved;
        true
    }

    fn stage(&self) -> Option<u64> {
        (self.state == State::Approved).then_some(self.revision)
    }

    fn finish(&mut self, job: u64, paths: &[&str], now: u64) -> bool {
        if self.stage() != Some(job) || now >= EXPIRES || paths != [REVIEW, STATES] {
            return false;
        }
        self.index = Some(job);
        true
    }

    fn lookup(&self, question: &str, now: u64) -> Option<Hit> {
        let hit = Hit(self.index?);
        self.open(hit, now)?;
        (search(question) == [REVIEW, STATES]).then_some(hit)
    }

    fn open(&self, hit: Hit, now: u64) -> Option<(u64, [&'static str; 2])> {
        (self.index == Some(hit.0)
            && self.stage() == Some(hit.0)
            && self.reader_allowed
            && now < EXPIRES)
            .then_some((hit.0, [REVIEW, STATES]))
    }

    fn withdraw(&mut self) {
        self.state = State::Withdrawn;
    }
}

const QUESTION: &str = "Can I resolve a wallet review with refundSafety UNKNOWN?";
const EXPIRES: u64 = 10;

#[test]
fn drafts_and_self_approval_never_reach_search() {
    let mut faq = Faq::draft();
    faq.reader_allowed = true;
    assert!(faq.lookup(QUESTION, 1).is_none());
    assert!(!faq.approve(1, Author));
    assert!(faq.stage().is_none());
    assert!(faq.approve(1, Reviewer));
    let job = faq.stage().unwrap();
    assert!(faq.lookup(QUESTION, 1).is_none());
    assert!(faq.finish(job, &[REVIEW, STATES], 1));
    assert!(faq.lookup("What does UNKNOWN mean?", 1).is_none());
    assert!(faq.lookup("REFUND_EVIDENCE_CONFLICTS", 1).is_none());
    for guide in super::GUIDES {
        let question = super::examples(guide).lines().next().unwrap();
        let hit = faq.lookup(question, 1).unwrap();
        assert_eq!(faq.open(hit, 1), Some((1, [REVIEW, STATES])));
    }
}

#[test]
fn recheck_access_on_lookup_and_when_reopening_a_result() {
    let mut faq = Faq::searchable();
    let hit = faq.lookup(QUESTION, 1).unwrap();
    faq.reader_allowed = false;
    assert!(faq.lookup(QUESTION, 2).is_none());
    assert!(faq.open(hit, 2).is_none());
    faq.reader_allowed = true;
    assert!(faq.open(hit, EXPIRES - 1).is_some());
    assert!(faq.lookup(QUESTION, EXPIRES).is_none());
    assert!(faq.open(hit, EXPIRES).is_none());
}

#[test]
fn editing_invalidates_approval_even_if_an_old_job_finishes_last() {
    let mut faq = Faq::searchable();
    let old = faq.lookup(QUESTION, 1).unwrap();
    let delayed = faq.stage().unwrap();
    faq.edit();
    assert!(faq.open(old, 2).is_none());
    assert!(!faq.approve(1, Reviewer));
    assert!(faq.stage().is_none());
    assert!(faq.approve(2, Reviewer));
    assert!(faq.finish(faq.stage().unwrap(), &[REVIEW, STATES], 2));
    assert!(!faq.finish(delayed, &[REVIEW, STATES], 3));
    assert!(faq.open(old, 3).is_none());
    let current = faq.lookup(QUESTION, 3).unwrap();
    assert_eq!(faq.open(current, 3), Some((2, [REVIEW, STATES])));
}

#[test]
fn incomplete_or_wrong_sources_stay_hidden_until_a_complete_retry() {
    let mut faq = Faq::draft();
    faq.reader_allowed = true;
    assert!(faq.approve(1, Reviewer));
    let job = faq.stage().unwrap();
    for paths in [&[REVIEW][..], &[REVIEW, REVIEW], &[REVIEW, super::CONFLICT]] {
        assert!(!faq.finish(job, paths, 1));
        assert!(faq.lookup(QUESTION, 1).is_none());
    }
    assert!(faq.finish(job, &[REVIEW, STATES], 1));
    assert!(faq.finish(job, &[REVIEW, STATES], 1));
    assert!(faq.lookup(QUESTION, 1).is_some());
}

#[test]
fn withdrawal_blocks_a_running_job_and_survives_an_index_rollback() {
    let mut faq = Faq::searchable();
    let hit = faq.lookup(QUESTION, 1).unwrap();
    let delayed = faq.stage().unwrap();
    let previous = faq.index;
    faq.withdraw();
    assert!(faq.open(hit, 2).is_none());
    assert!(!faq.approve(1, Reviewer));
    assert!(!faq.finish(delayed, &[REVIEW, STATES], 2));
    faq.index = None;
    assert!(faq.open(hit, 2).is_none());
    faq.index = previous;
    assert!(faq.lookup(QUESTION, 2).is_none());
    assert!(faq.open(hit, 2).is_none());
}

#[test]
fn indexing_does_not_grant_access_or_extend_the_review_period() {
    let mut faq = Faq::draft();
    assert!(faq.approve(1, Reviewer));
    let job = faq.stage().unwrap();
    assert!(faq.finish(job, &[REVIEW, STATES], 1));
    assert!(faq.lookup(QUESTION, 1).is_none());
    faq.edit();
    assert!(faq.approve(2, Reviewer));
    faq.reader_allowed = true;
    assert!(faq.lookup(QUESTION, 2).is_none());
    assert!(!faq.finish(faq.stage().unwrap(), &[REVIEW, STATES], EXPIRES));
}
