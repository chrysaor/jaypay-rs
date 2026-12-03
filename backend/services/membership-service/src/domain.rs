use std::fmt;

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
    pub membership_id: String,
    pub name: String,
    pub email: String,
    pub address: String,
    pub corp: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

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
