use axum::http::StatusCode;
use axum::response::Response;

use crate::error::Refusal;

pub const PAGE_SIZE: i64 = 50;
pub const LARGEST_PAGE: i64 = 200;

pub const INVALID_PAGE: Refusal = Refusal {
    error: "INVALID_PAGE",
    message: "Send size as a whole number from 1 to 200 and before as the nextBefore of the page before.",
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Page {
    pub before: Option<i64>,
    pub size: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed<T> {
    pub items: Vec<T>,
    pub next_before: Option<i64>,
}

impl Page {
    pub fn asked(query: &[(String, String)]) -> Result<Self, Box<Response>> {
        let invalid = || Box::new(INVALID_PAGE.answer(StatusCode::BAD_REQUEST));
        let whole = |name: &str| -> Result<Option<i64>, Box<Response>> {
            let mut values = query
                .iter()
                .filter(|(key, _)| key == name)
                .map(|(_, value)| value);
            match (values.next(), values.next()) {
                (None, _) => Ok(None),
                (Some(value), None) => value.parse().map(Some).map_err(|_| invalid()),
                _ => Err(invalid()),
            }
        };
        let before = whole("before")?;
        let size = whole("size")?.unwrap_or(PAGE_SIZE);
        if (1..=LARGEST_PAGE).contains(&size) && before.is_none_or(|before| before > 0) {
            Ok(Self { before, size })
        } else {
            Err(invalid())
        }
    }

    pub fn one_more(&self) -> i64 {
        self.size + 1
    }

    pub fn cut<T>(&self, mut found: Vec<T>, id: impl Fn(&T) -> i64) -> Listed<T> {
        let size = usize::try_from(self.size).unwrap_or(usize::MAX);
        let more = found.len() > size;
        found.truncate(size);
        let next_before = more.then(|| found.last().map(&id)).flatten();
        Listed {
            items: found,
            next_before,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(pairs: &[(&str, &str)]) -> Option<Page> {
        let query: Vec<(String, String)> = pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect();
        Page::asked(&query).ok()
    }

    #[test]
    fn a_page_holds_1_to_200_rows_50_unless_asked_and_starts_before_a_positive_id() {
        assert_eq!(
            asked(&[]),
            Some(Page {
                before: None,
                size: 50
            })
        );
        assert_eq!(
            asked(&[("size", "200"), ("before", "9")]),
            Some(Page {
                before: Some(9),
                size: 200
            })
        );
        for refused in [
            &[("size", "0")][..],
            &[("size", "201")],
            &[("size", "x")],
            &[("before", "0")],
            &[("before", "1"), ("before", "2")],
        ] {
            assert_eq!(asked(refused), None, "{refused:?}");
        }
    }

    #[test]
    fn a_page_cut_names_the_last_id_only_when_more_rows_follow() {
        let page = Page {
            before: None,
            size: 2,
        };

        assert_eq!(
            page.cut(vec![9, 8, 7], |id| *id),
            Listed {
                items: vec![9, 8],
                next_before: Some(8)
            }
        );
        assert_eq!(
            page.cut(vec![9, 8], |id| *id),
            Listed {
                items: vec![9, 8],
                next_before: None
            }
        );
    }
}
