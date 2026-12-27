use std::fmt;

use time::OffsetDateTime;

pub const LONGEST_TEXT: usize = 255;
pub const LARGEST_PAGE: i32 = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MembershipId(i64);

impl MembershipId {
    pub fn new(number: i64) -> Self {
        Self(number)
    }

    pub fn parse(value: &str) -> Option<Self> {
        value.parse().ok().map(Self)
    }

    pub fn number(self) -> i64 {
        self.0
    }
}

impl std::fmt::Display for MembershipId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Membership {
    pub id: MembershipId,
    pub name: Option<String>,
    pub email: Option<String>,
    pub address: Option<String>,
    pub valid: bool,
    pub corp: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredMember {
    pub name: String,
    pub sealed_email: String,
    pub address: String,
    pub valid: bool,
    pub corp: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct MemberPage {
    pub members: Vec<Membership>,
    pub page: i32,
    pub size: i32,
    pub total: i64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Search {
    Everyone,
    Name(String),
    Id(Option<MembershipId>),
}

impl Search {
    pub fn parse(search: &str) -> Self {
        if search.is_empty() {
            Self::Everyone
        } else if search.bytes().all(|byte| byte.is_ascii_digit()) {
            Self::Id(MembershipId::parse(search))
        } else {
            Self::Name(search.to_lowercase())
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageRequest {
    pub page: i32,
    pub size: i32,
}

impl PageRequest {
    pub fn new(page: i32, size: i32) -> Self {
        Self {
            page: page.max(0),
            size: size.clamp(1, LARGEST_PAGE),
        }
    }

    pub fn offset(self) -> i64 {
        i64::from(self.page) * i64::from(self.size)
    }
}

fn java_regex_whitespace(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

pub fn well_formed_email(email: &str) -> bool {
    let plain = |part: &str, dot_allowed: bool| {
        !part.is_empty()
            && !part.bytes().any(|byte| {
                byte == b'@' || java_regex_whitespace(byte) || !dot_allowed && byte == b'.'
            })
    };
    let Some((local, domain)) = email.split_once('@') else {
        return false;
    };
    let labels: Vec<&str> = domain.split('.').collect();
    plain(local, true) && labels.len() >= 2 && labels.iter().all(|label| plain(label, false))
}

#[derive(Clone, PartialEq, Eq)]
pub struct SignUp {
    pub name: String,
    pub email: String,
    pub password: String,
    pub address: String,
    pub corp: bool,
}

impl fmt::Debug for SignUp {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SignUp")
            .field("name", &self.name)
            .field("email", &self.email)
            .field("address", &self.address)
            .field("corp", &self.corp)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    pub membership_id: MembershipId,
    pub name: String,
    pub email: String,
    pub address: String,
    pub corp: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Name,
    Email,
    Address,
    Valid,
    Corp,
}

impl Field {
    pub const ALL: [Field; 5] = [
        Field::Name,
        Field::Email,
        Field::Address,
        Field::Valid,
        Field::Corp,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Name => "NAME",
            Self::Email => "EMAIL",
            Self::Address => "ADDRESS",
            Self::Valid => "VALID",
            Self::Corp => "CORP",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|field| field.as_str() == value)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldChange {
    pub field: Field,
    pub before: Option<String>,
    pub after: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub name: Option<String>,
    pub email: Option<String>,
    pub address: Option<String>,
    pub valid: bool,
    pub corp: bool,
}

impl Profile {
    fn values(&self) -> [(Field, Option<String>); 5] {
        [
            (Field::Name, self.name.clone()),
            (Field::Email, self.email.clone()),
            (Field::Address, self.address.clone()),
            (Field::Valid, Some(self.valid.to_string())),
            (Field::Corp, Some(self.corp.to_string())),
        ]
    }

    pub fn changes_from(&self, before: Option<&Profile>) -> Vec<FieldChange> {
        let before = before.map(Profile::values);
        self.values()
            .into_iter()
            .enumerate()
            .filter_map(|(index, (field, after))| {
                let before = before.as_ref().and_then(|values| values[index].1.clone());
                (before != after).then_some(FieldChange {
                    field,
                    before,
                    after,
                })
            })
            .collect()
    }

    pub fn removed(&self) -> Vec<FieldChange> {
        self.values()
            .into_iter()
            .map(|(field, before)| FieldChange {
                field,
                before,
                after: None,
            })
            .collect()
    }
}

pub const INSIDE_THE_NETWORK: &str = "INSIDE_THE_NETWORK";
pub const SIGNED_UP_INSIDE: &str =
    "Signed up by a request from inside the network, which names no person";
pub const SIGN_UP_UNDONE: &str = "SIGN_UP_UNDONE";
pub const SIGN_UP_UNDONE_REASON: &str =
    "The sign-in service did not create the account, so the sign-up was undone";
pub const BY_THIS_SERVICE: &str = "SELF";
pub const ACCOUNT_CHECK: &str = "ACCOUNT_CHECK";
pub const ACCOUNT_CHECK_REASON: &str =
    "Asked the sign-in service whether it holds the account of a sign-up that did not finish";
pub const ACCOUNT_CHECK_ATTEMPTS: i32 = 5;
pub const BANK_ACCOUNT_CONFIRMED: &str = "BANK_ACCOUNT_CONFIRMED";
pub const BANK_ACCOUNT_CONFIRMED_REASON: &str =
    "A service told that the bank confirmed an account the member registered";
pub const SIGN_UP_AGAIN: &str = "SIGN_UP_AGAIN";
pub const SIGN_UP_AGAIN_REASON: &str = "The same email address signed up again before the account of its first sign-up was confirmed, so the sign-up went on with the new values";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountAction {
    Check,
    CheckAgain,
    SignUpAgain,
}

impl AccountAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Check => "CHECK",
            Self::CheckAgain => "CHECK_AGAIN",
            Self::SignUpAgain => "SIGN_UP_AGAIN",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountCheck {
    Created,
    Missing,
    NotAnswered,
    Resumed,
    Existed,
}

impl AccountCheck {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Created => "ACCOUNT_CREATED",
            Self::Missing => "ACCOUNT_MISSING",
            Self::NotAnswered => "NOT_ANSWERED",
            Self::Resumed => "SIGN_UP_RESUMED",
            Self::Existed => "ACCOUNT_EXISTED",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingAccount {
    pub id: MembershipId,
    pub name: Option<String>,
    pub pending_since: OffsetDateTime,
    pub checks: i32,
}

impl PendingAccount {
    pub fn given_up(&self) -> bool {
        self.checks >= ACCOUNT_CHECK_ATTEMPTS
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StaffReason {
    pub code: String,
    pub note: String,
    pub reference: Option<String>,
    pub staff: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChangedBy {
    Staff(StaffReason),
    Member,
    MemberSigningUpAgain,
    System {
        code: &'static str,
        reason: &'static str,
        service: String,
        proof: &'static str,
    },
}

impl ChangedBy {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Staff(_) => "STAFF",
            Self::Member | Self::MemberSigningUpAgain => "MEMBER",
            Self::System { .. } => "SYSTEM",
        }
    }

    pub fn signing_up_again(self) -> Self {
        match self {
            Self::Member => Self::MemberSigningUpAgain,
            other => other,
        }
    }

    pub fn staff(&self) -> Option<&str> {
        match self {
            Self::Staff(reason) => Some(&reason.staff),
            _ => None,
        }
    }

    pub fn reason_code(&self) -> Option<&str> {
        match self {
            Self::Staff(reason) => Some(&reason.code),
            Self::Member => None,
            Self::MemberSigningUpAgain => Some(SIGN_UP_AGAIN),
            Self::System { code, .. } => Some(code),
        }
    }

    pub fn reason(&self) -> Option<&str> {
        match self {
            Self::Staff(reason) => Some(&reason.note),
            Self::Member => None,
            Self::MemberSigningUpAgain => Some(SIGN_UP_AGAIN_REASON),
            Self::System { reason, .. } => Some(reason),
        }
    }

    pub fn reference(&self) -> Option<&str> {
        match self {
            Self::Staff(reason) => reason.reference.as_deref(),
            _ => None,
        }
    }

    pub fn service(&self) -> Option<&str> {
        match self {
            Self::System { service, .. } => Some(service),
            _ => None,
        }
    }
    pub fn service_proof(&self) -> Option<&'static str> {
        match self {
            Self::System { proof, .. } => Some(proof),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordedChange {
    pub id: i64,
    pub change: FieldChange,
    pub changed_by: String,
    pub staff: Option<String>,
    pub reason_code: Option<String>,
    pub reason: Option<String>,
    pub reference: Option<String>,
    pub service: Option<String>,
    pub service_proof: Option<String>,
    pub changed_at: OffsetDateTime,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_of_a_profile_names_each_field_whose_value_differs_and_every_field_of_a_new_one() {
        let profile = |name: &str, corp| Profile {
            name: Some(name.to_owned()),
            email: Some("kim@example.com".to_owned()),
            address: Some("Seoul".to_owned()),
            valid: true,
            corp,
        };
        let change = |field, before: Option<&str>, after: Option<&str>| FieldChange {
            field,
            before: before.map(str::to_owned),
            after: after.map(str::to_owned),
        };
        let kim = profile("Kim", false);

        assert_eq!(
            kim.changes_from(None),
            [
                change(Field::Name, None, Some("Kim")),
                change(Field::Email, None, Some("kim@example.com")),
                change(Field::Address, None, Some("Seoul")),
                change(Field::Valid, None, Some("true")),
                change(Field::Corp, None, Some("false")),
            ]
        );
        assert_eq!(kim.changes_from(Some(&kim)), []);
        assert_eq!(
            profile("Kim Jay", true).changes_from(Some(&kim)),
            [
                change(Field::Name, Some("Kim"), Some("Kim Jay")),
                change(Field::Corp, Some("false"), Some("true")),
            ]
        );
        assert_eq!(kim.removed()[0], change(Field::Name, Some("Kim"), None));
        for field in Field::ALL {
            assert_eq!(Field::parse(field.as_str()), Some(field));
        }
    }

    #[test]
    fn a_sign_up_is_printed_without_its_password() {
        let password = std::process::id().to_string().repeat(4);
        let sign_up = SignUp {
            name: "Kim Jay".to_owned(),
            email: "kim@example.com".to_owned(),
            password: password.clone(),
            address: "Seoul".to_owned(),
            corp: false,
        };

        let printed = format!("{sign_up:?}");

        assert!(printed.contains("kim@example.com"), "{printed}");
        assert!(!printed.contains(&password), "{printed}");
    }

    #[test]
    fn takes_an_email_of_the_form_the_java_pattern_takes() {
        for email in [
            "kim@example.com",
            "first.last+tag@mail.example.co.kr",
            "o'brien@example.com",
            "k\u{a0}m@example.com",
        ] {
            assert!(well_formed_email(email), "{email}");
        }
        for email in [
            "kim",
            "kim@",
            "@example.com",
            "kim@example",
            "kim@example.",
            "kim@.example.com",
            "kim@@example.com",
            "kim @example.com",
            " kim@example.com",
            "kim@exa\tmple.com",
            "kim@example..com",
        ] {
            assert!(!well_formed_email(email), "{email}");
        }
    }

    #[test]
    fn a_search_of_digits_names_a_member_and_any_other_search_a_part_of_a_name() {
        assert_eq!(Search::parse(""), Search::Everyone);
        assert_eq!(Search::parse("42"), Search::Id(Some(MembershipId::new(42))));
        assert_eq!(Search::parse("99999999999999999999999"), Search::Id(None));
        assert_eq!(Search::parse("Kim 42"), Search::Name("kim 42".to_owned()));
        assert_eq!(Search::parse("-42"), Search::Name("-42".to_owned()));
    }

    #[test]
    fn a_page_counts_from_zero_and_holds_one_to_one_hundred_members() {
        assert_eq!(PageRequest::new(-3, 0), PageRequest { page: 0, size: 1 });
        assert_eq!(
            PageRequest::new(2, 100_000),
            PageRequest { page: 2, size: 100 }
        );
        assert_eq!(PageRequest::new(i32::MAX, 100).offset(), 214_748_364_700);
    }
}
