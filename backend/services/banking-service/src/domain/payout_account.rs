use jaypay_business_zone::{BusinessZone, HolidaysNotListed, banking_day_after, is_banking_day};
use time::{Date, OffsetDateTime};

use super::{BusinessNumber, compared};

const WAITS_BANKING_DAYS: u8 = 2;
const PAYOUTS_START_AT_HOUR: u8 = 9;
const LONGEST_ACCOUNT_NUMBER: usize = 64;

const BANKS: [(&str, &str); 24] = [
    ("002", "Korea Development Bank"),
    ("003", "Industrial Bank of Korea"),
    ("004", "KB Kookmin Bank"),
    ("007", "Suhyup Bank"),
    ("011", "NH Nonghyup Bank"),
    ("012", "Local Nonghyup"),
    ("020", "Woori Bank"),
    ("023", "SC First Bank"),
    ("027", "Citibank Korea"),
    ("031", "iM Bank"),
    ("032", "Busan Bank"),
    ("034", "Gwangju Bank"),
    ("035", "Jeju Bank"),
    ("037", "Jeonbuk Bank"),
    ("039", "Kyongnam Bank"),
    ("045", "MG Community Credit Cooperatives"),
    ("048", "Shinhyup"),
    ("050", "Savings Banks"),
    ("071", "Korea Post"),
    ("081", "Hana Bank"),
    ("088", "Shinhan Bank"),
    ("089", "K bank"),
    ("090", "KakaoBank"),
    ("092", "Toss Bank"),
];

const WRITTEN_NAMES: [(&str, &str); 5] = [
    ("kb", "004"),
    ("kbbank", "004"),
    ("kookminbank", "004"),
    ("nhbank", "011"),
    ("shinhan", "088"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ListedBank {
    code: &'static str,
    name: &'static str,
}

impl ListedBank {
    pub fn coded(code: &str) -> Option<Self> {
        BANKS
            .into_iter()
            .find(|(listed, _)| *listed == code)
            .map(|(code, name)| Self { code, name })
    }

    pub fn written(name: &str) -> Option<Self> {
        let asked = without_spaces(name);
        BANKS
            .into_iter()
            .find(|(_, listed)| without_spaces(listed) == asked)
            .map(|(code, _)| code)
            .or_else(|| {
                WRITTEN_NAMES
                    .into_iter()
                    .find(|(written, _)| *written == asked)
                    .map(|(_, code)| code)
            })
            .and_then(Self::coded)
    }

    pub fn code(self) -> &'static str {
        self.code
    }

    pub fn name(self) -> &'static str {
        self.name
    }
}

fn without_spaces(name: &str) -> String {
    name.split_whitespace().collect::<String>().to_lowercase()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Destination {
    bank: ListedBank,
    account_number: String,
}

impl Destination {
    pub fn named(bank_code: &str, account_number: &str) -> Option<Self> {
        Self::at(ListedBank::coded(bank_code)?, account_number)
    }

    pub fn at(bank: ListedBank, account_number: &str) -> Option<Self> {
        let account_number = compared(account_number);
        ((1..=LONGEST_ACCOUNT_NUMBER).contains(&account_number.chars().count())
            && account_number.chars().any(|letter| letter.is_ascii_digit())
            && !account_number.chars().any(char::is_control))
        .then_some(Self {
            bank,
            account_number,
        })
    }

    pub fn bank(&self) -> ListedBank {
        self.bank
    }

    pub fn account_number(&self) -> &str {
        &self.account_number
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Admission,
    Seed,
    Merchant,
}

impl Source {
    const ALL: [Self; 3] = [Self::Admission, Self::Seed, Self::Merchant];

    pub fn name(self) -> &'static str {
        match self {
            Self::Admission => "ADMISSION",
            Self::Seed => "SEED",
            Self::Merchant => "MERCHANT",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|source| source.name() == name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Expected {
    NoDesignation,
    Revision(i64),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Designating {
    pub merchant_id: i64,
    pub destination: Destination,
    pub holder: BusinessNumber,
    pub source: Source,
    pub actor: String,
    pub expected: Expected,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Designation {
    pub merchant_id: i64,
    pub revision: i64,
    pub account_id: i64,
    pub destination: Destination,
    pub holder: BusinessNumber,
    pub source: Source,
    pub designated_at: OffsetDateTime,
    pub eligible_at: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decided {
    Designate { revision: i64 },
    Keep(Designation),
    ChangedMeanwhile(Designation),
    NotDesignated,
}

impl Designating {
    pub fn against(&self, current: Option<Designation>) -> Decided {
        match (self.expected, current) {
            (Expected::NoDesignation, None) => Decided::Designate { revision: 1 },
            (Expected::NoDesignation, Some(first))
                if self.source == Source::Merchant && first.destination != self.destination =>
            {
                Decided::ChangedMeanwhile(first)
            }
            (Expected::NoDesignation, Some(first)) => Decided::Keep(first),
            (Expected::Revision(_), None) => Decided::NotDesignated,
            (Expected::Revision(_), Some(now)) if now.destination == self.destination => {
                Decided::Keep(now)
            }
            (Expected::Revision(seen), Some(now)) if now.revision == seen => {
                Decided::Designate { revision: seen + 1 }
            }
            (Expected::Revision(_), Some(now)) => Decided::ChangedMeanwhile(now),
        }
    }
}

pub fn eligible_at(
    zone: &BusinessZone,
    designated_at: OffsetDateTime,
) -> Result<OffsetDateTime, HolidaysNotListed> {
    let unreadable = HolidaysNotListed {
        year: designated_at.year(),
    };
    let day = zone.day_of(designated_at).ok_or(unreadable)?;
    let first = banking_day_after(day, WAITS_BANKING_DAYS)?;
    zone.at_hour(first, PAYOUTS_START_AT_HOUR)
        .ok_or(HolidaysNotListed { year: first.year() })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotSentBecause {
    AccountChanged,
    DayOver,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Leaving {
    Now,
    Later,
    Never(NotSentBecause),
}

pub fn leaving(
    zone: &BusinessZone,
    addressed_to: i64,
    payout_day: Date,
    current: &Designation,
    at: OffsetDateTime,
) -> Result<Leaving, HolidaysNotListed> {
    if addressed_to != current.revision {
        return Ok(Leaving::Never(NotSentBecause::AccountChanged));
    }
    let unreadable = HolidaysNotListed { year: at.year() };
    let today = zone.day_of(at).ok_or(unreadable)?;
    if payout_day < today {
        return Ok(Leaving::Never(NotSentBecause::DayOver));
    }
    let opens = zone
        .at_hour(today, PAYOUTS_START_AT_HOUR)
        .ok_or(HolidaysNotListed { year: today.year() })?;
    if payout_day > today || at < current.eligible_at || at < opens || !is_banking_day(today)? {
        return Ok(Leaving::Later);
    }
    Ok(Leaving::Now)
}

#[cfg(test)]
mod tests {
    use time::{
        Date,
        Month::{self, *},
    };

    use super::*;

    fn in_tokyo(year: i32, month: Month, day: u8, hour: u8, minute: u8) -> OffsetDateTime {
        Date::from_calendar_date(year, month, day)
            .unwrap()
            .with_hms(hour, minute, 0)
            .unwrap()
            .assume_offset(time::UtcOffset::from_hms(9, 0, 0).unwrap())
    }

    #[test]
    fn a_designation_waits_until_nine_in_tokyo_on_the_second_banking_day_after_its_day() {
        let zone = BusinessZone::named("Asia/Tokyo").unwrap();
        for (designated, eligible) in [
            (
                in_tokyo(2027, January, 18, 0, 0),
                in_tokyo(2027, January, 20, 9, 0),
            ),
            (
                in_tokyo(2027, January, 18, 23, 59),
                in_tokyo(2027, January, 20, 9, 0),
            ),
            (
                in_tokyo(2027, January, 20, 10, 0),
                in_tokyo(2027, January, 22, 9, 0),
            ),
            (
                in_tokyo(2027, January, 15, 10, 0),
                in_tokyo(2027, January, 19, 9, 0),
            ),
            (
                in_tokyo(2027, January, 16, 10, 0),
                in_tokyo(2027, January, 19, 9, 0),
            ),
            (
                in_tokyo(2026, December, 31, 10, 0),
                in_tokyo(2027, January, 5, 9, 0),
            ),
        ] {
            assert_eq!(eligible_at(&zone, designated), Ok(eligible), "{designated}");
        }
        assert_eq!(
            eligible_at(&zone, in_tokyo(2098, December, 31, 10, 0)),
            Err(HolidaysNotListed { year: 2099 })
        );
    }

    fn designated(revision: i64, eligible_at: OffsetDateTime) -> Designation {
        Designation {
            merchant_id: 1,
            revision,
            account_id: 7,
            destination: Destination::named("004", "110").unwrap(),
            holder: BusinessNumber::parse("0000000017").unwrap(),
            source: Source::Merchant,
            designated_at: eligible_at - time::Duration::days(2),
            eligible_at,
        }
    }

    #[test]
    fn a_batch_leaves_on_its_banking_day_from_nine_to_an_account_that_waited() {
        use Leaving::*;
        use NotSentBecause::*;
        let zone = BusinessZone::named("Asia/Tokyo").unwrap();
        let january = |day| Date::from_calendar_date(2027, January, day).unwrap();
        let waited = in_tokyo(2027, January, 14, 9, 0);
        let waits = in_tokyo(2027, January, 20, 9, 0);
        for (addressed_to, payout_day, eligible_at, at, expected) in [
            (3, 18, waited, in_tokyo(2027, January, 18, 9, 0), Now),
            (3, 18, waited, in_tokyo(2027, January, 18, 23, 59), Now),
            (3, 20, waits, in_tokyo(2027, January, 20, 9, 0), Now),
            (3, 18, waited, in_tokyo(2027, January, 18, 8, 59), Later),
            (3, 19, waited, in_tokyo(2027, January, 18, 10, 0), Later),
            (3, 18, waits, in_tokyo(2027, January, 18, 10, 0), Later),
            (3, 17, waited, in_tokyo(2027, January, 17, 10, 0), Later),
            (
                3,
                18,
                waited,
                in_tokyo(2027, January, 19, 0, 0),
                Never(DayOver),
            ),
            (
                3,
                18,
                waits,
                in_tokyo(2027, January, 19, 0, 0),
                Never(DayOver),
            ),
            (
                3,
                17,
                waited,
                in_tokyo(2027, January, 18, 0, 0),
                Never(DayOver),
            ),
            (
                2,
                18,
                waited,
                in_tokyo(2027, January, 18, 10, 0),
                Never(AccountChanged),
            ),
            (
                2,
                18,
                waits,
                in_tokyo(2027, January, 18, 8, 0),
                Never(AccountChanged),
            ),
            (
                1,
                18,
                waits,
                in_tokyo(2027, January, 19, 0, 0),
                Never(AccountChanged),
            ),
        ] {
            assert_eq!(
                leaving(
                    &zone,
                    addressed_to,
                    january(payout_day),
                    &designated(3, eligible_at),
                    at
                ),
                Ok(expected),
                "{addressed_to} {payout_day} {eligible_at} {at}"
            );
        }
        let unlisted = in_tokyo(2099, January, 5, 10, 0);
        assert_eq!(
            leaving(&zone, 3, unlisted.date(), &designated(3, waited), unlisted),
            Err(HolidaysNotListed { year: 2099 })
        );
    }

    #[test]
    fn a_destination_is_a_listed_bank_and_an_account_number_without_its_separators() {
        let one = Destination::named("004", " 0110-12 3 ").unwrap();
        assert_eq!(one.account_number(), "0110123");
        assert_eq!(one, Destination::named("004", "0110123").unwrap());
        assert_ne!(one, Destination::named("004", "110123").unwrap());
        assert_ne!(one, Destination::named("088", "0110123").unwrap());
        assert_eq!(
            Destination::named("004", "100-1-refused")
                .unwrap()
                .account_number(),
            "100-1-refused"
        );
        for (bank, number) in [
            ("4", "110"),
            ("999", "110"),
            ("KB bank", "110"),
            ("004", ""),
            ("004", " - "),
            ("004", "abc"),
            ("004", "1\u{0}a"),
        ] {
            assert_eq!(Destination::named(bank, number), None, "{bank} {number:?}");
        }
        assert_eq!(Destination::named("004", &"1".repeat(65)), None);
    }

    #[test]
    fn a_written_name_gives_a_bank_only_when_it_is_known_to_mean_that_one() {
        for (name, code) in [
            ("KB", "004"),
            ("KB bank", "004"),
            (" kookmin  Bank ", "004"),
            ("KB Kookmin Bank", "004"),
            ("Shinhan", "088"),
            ("SHINHAN BANK", "088"),
            ("Woori bank", "020"),
        ] {
            assert_eq!(
                ListedBank::written(name).map(ListedBank::code),
                Some(code),
                "{name}"
            );
        }
        for name in ["", " ", "bank", "004", "Jay Bank", "KB Shinhan"] {
            assert_eq!(ListedBank::written(name), None, "{name}");
        }
        for (name, code) in WRITTEN_NAMES {
            assert_eq!(without_spaces(name), name);
            assert_eq!(ListedBank::written(name), ListedBank::coded(code));
            assert!(ListedBank::coded(code).is_some(), "{name}");
        }
    }

    #[test]
    fn every_bank_is_listed_once_by_three_digits() {
        assert!(BANKS.is_sorted_by(|(one, _), (next, _)| one < next));
        assert!(
            BANKS
                .iter()
                .all(|(code, _)| code.len() == 3 && code.bytes().all(|byte| byte.is_ascii_digit()))
        );
    }
}
