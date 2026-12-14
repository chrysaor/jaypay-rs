use axum::http::StatusCode;
use axum::response::Response;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::error::Refusal;

pub const PAGE_SIZE: i64 = 50;
pub const LARGEST_PAGE: i64 = 200;

pub const INVALID_PAGE: Refusal = Refusal {
    error: "INVALID_PAGE",
    message: "Send size as a whole number from 1 to 200 and before as the nextBefore of the page before.",
};

pub const INVALID_QUEUE_PAGE: Refusal = Refusal {
    error: "INVALID_QUEUE_PAGE",
    message: "Send size as a whole number from 1 to 200 and after as the nextAfter of the page before.",
};

pub trait MarkId: Sized {
    fn written(&self) -> String;
    fn read(text: &str) -> Option<Self>;
}

impl MarkId for i64 {
    fn written(&self) -> String {
        self.to_string()
    }

    fn read(text: &str) -> Option<Self> {
        text.parse().ok().filter(|id| *id > 0)
    }
}

impl MarkId for Uuid {
    fn written(&self) -> String {
        self.to_string()
    }

    fn read(text: &str) -> Option<Self> {
        Uuid::parse_str(text).ok()
    }
}

impl MarkId for String {
    fn written(&self) -> String {
        self.clone()
    }

    fn read(text: &str) -> Option<Self> {
        (!text.is_empty()).then(|| text.to_owned())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mark<I = i64> {
    pub since: OffsetDateTime,
    pub id: I,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueuePage<I = i64> {
    pub after: Option<Mark<I>>,
    pub size: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Queued<T> {
    pub items: Vec<T>,
    pub next_after: Option<String>,
}

pub fn sends_no_page(query: &[(String, String)]) -> bool {
    !query
        .iter()
        .any(|(key, _)| matches!(key.as_str(), "size" | "before" | "after"))
}

fn one_value<'a>(query: &'a [(String, String)], name: &str) -> Result<Option<&'a str>, ()> {
    let mut values = query
        .iter()
        .filter(|(key, _)| key == name)
        .map(|(_, value)| value.as_str());
    match (values.next(), values.next()) {
        (None, _) => Ok(None),
        (Some(value), None) => Ok(Some(value)),
        _ => Err(()),
    }
}

impl<I: MarkId> Mark<I> {
    fn text(&self) -> String {
        format!(
            "{}.{}",
            self.since.unix_timestamp_nanos() / 1000,
            self.id.written()
        )
    }

    fn parse(text: &str) -> Option<Self> {
        let (micros, id) = text.split_once('.')?;
        let micros: i64 = micros.parse().ok()?;
        let id = I::read(id)?;
        let since = OffsetDateTime::from_unix_timestamp_nanos(i128::from(micros) * 1000).ok()?;
        Some(Self { since, id })
    }
}

impl<I: MarkId> QueuePage<I> {
    pub fn asked(query: &[(String, String)]) -> Result<Self, Box<Response>> {
        let invalid = || Box::new(INVALID_QUEUE_PAGE.answer(StatusCode::BAD_REQUEST));
        if query.iter().any(|(key, _)| key == "before") {
            return Err(invalid());
        }
        let after = match one_value(query, "after").map_err(|()| invalid())? {
            None => None,
            Some(text) => Some(Mark::parse(text).ok_or_else(invalid)?),
        };
        let size = match one_value(query, "size").map_err(|()| invalid())? {
            None => PAGE_SIZE,
            Some(text) => text.parse().map_err(|_| invalid())?,
        };
        if (1..=LARGEST_PAGE).contains(&size) {
            Ok(Self { after, size })
        } else {
            Err(invalid())
        }
    }

    pub fn one_more(&self) -> i64 {
        self.size + 1
    }

    pub fn cut<T>(&self, mut found: Vec<T>, mark: impl Fn(&T) -> Mark<I>) -> Queued<T> {
        let size = usize::try_from(self.size).unwrap_or(usize::MAX);
        let more = found.len() > size;
        found.truncate(size);
        let next_after = more
            .then(|| found.last().map(|last| mark(last).text()))
            .flatten();
        Queued {
            items: found,
            next_after,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HistoryPage<I = i64> {
    pub before: Option<Mark<I>>,
    pub size: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct History<T> {
    pub items: Vec<T>,
    pub next_before: Option<String>,
}

impl<I: MarkId> HistoryPage<I> {
    pub fn asked(query: &[(String, String)]) -> Result<Self, Box<Response>> {
        let invalid = || Box::new(INVALID_PAGE.answer(StatusCode::BAD_REQUEST));
        if query.iter().any(|(key, _)| key == "after") {
            return Err(invalid());
        }
        let before = match one_value(query, "before").map_err(|()| invalid())? {
            None => None,
            Some(text) => Some(Mark::parse(text).ok_or_else(invalid)?),
        };
        let size = match one_value(query, "size").map_err(|()| invalid())? {
            None => PAGE_SIZE,
            Some(text) => text.parse().map_err(|_| invalid())?,
        };
        if (1..=LARGEST_PAGE).contains(&size) {
            Ok(Self { before, size })
        } else {
            Err(invalid())
        }
    }

    pub fn one_more(&self) -> i64 {
        self.size + 1
    }

    pub fn cut<T>(&self, mut found: Vec<T>, mark: impl Fn(&T) -> Mark<I>) -> History<T> {
        let size = usize::try_from(self.size).unwrap_or(usize::MAX);
        let more = found.len() > size;
        found.truncate(size);
        let next_before = more
            .then(|| found.last().map(|last| mark(last).text()))
            .flatten();
        History {
            items: found,
            next_before,
        }
    }
}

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyPage<I = i64> {
    pub after: Option<I>,
    pub size: i64,
}

impl<I: MarkId> KeyPage<I> {
    pub fn asked(query: &[(String, String)]) -> Result<Self, Box<Response>> {
        let invalid = || Box::new(INVALID_QUEUE_PAGE.answer(StatusCode::BAD_REQUEST));
        if query.iter().any(|(key, _)| key == "before") {
            return Err(invalid());
        }
        let after = match one_value(query, "after").map_err(|()| invalid())? {
            None => None,
            Some(text) => Some(I::read(text).ok_or_else(invalid)?),
        };
        let size = match one_value(query, "size").map_err(|()| invalid())? {
            None => PAGE_SIZE,
            Some(text) => text.parse().map_err(|_| invalid())?,
        };
        if (1..=LARGEST_PAGE).contains(&size) {
            Ok(Self { after, size })
        } else {
            Err(invalid())
        }
    }

    pub fn one_more(&self) -> i64 {
        self.size + 1
    }

    pub fn cut<T>(&self, mut found: Vec<T>, key: impl Fn(&T) -> I) -> Queued<T> {
        let size = usize::try_from(self.size).unwrap_or(usize::MAX);
        let more = found.len() > size;
        found.truncate(size);
        let next_after = more
            .then(|| found.last().map(|last| key(last).written()))
            .flatten();
        Queued {
            items: found,
            next_after,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key_asked(pairs: &[(&str, &str)]) -> Option<KeyPage> {
        let query: Vec<(String, String)> = pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect();
        KeyPage::asked(&query).ok()
    }

    #[test]
    fn a_page_by_key_holds_1_to_200_rows_after_the_key_of_the_last_row_and_refuses_before() {
        assert_eq!(
            key_asked(&[]),
            Some(KeyPage {
                after: None,
                size: 50
            })
        );
        assert_eq!(
            key_asked(&[("size", "2"), ("after", "9")]),
            Some(KeyPage {
                after: Some(9),
                size: 2
            })
        );
        for refused in [
            &[("size", "0")][..],
            &[("size", "201")],
            &[("after", "x")],
            &[("after", "0")],
            &[("after", "1"), ("after", "2")],
            &[("before", "1")],
        ] {
            assert_eq!(key_asked(refused), None, "{refused:?}");
        }
        let page = KeyPage::<i64> {
            after: None,
            size: 2,
        };
        let cut = page.cut(vec![3, 5, 8], |row| *row);
        assert_eq!(cut.items, [3, 5]);
        assert_eq!(cut.next_after.as_deref(), Some("5"));
        assert_eq!(page.cut(vec![3, 5], |row| *row).next_after, None);
    }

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

    fn queue_asked(pairs: &[(&str, &str)]) -> Option<QueuePage> {
        let query: Vec<(String, String)> = pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect();
        QueuePage::asked(&query).ok()
    }

    fn mark(micros: i64, id: i64) -> Mark {
        Mark {
            since: OffsetDateTime::from_unix_timestamp_nanos(i128::from(micros) * 1000).unwrap(),
            id,
        }
    }

    #[test]
    fn a_queue_page_holds_1_to_200_rows_50_unless_asked_and_starts_after_a_mark_it_answered() {
        assert_eq!(
            queue_asked(&[]),
            Some(QueuePage {
                after: None,
                size: 50
            })
        );
        assert_eq!(
            queue_asked(&[("size", "200"), ("after", "1765700000123456.42")]),
            Some(QueuePage {
                after: Some(mark(1_765_700_000_123_456, 42)),
                size: 200
            })
        );
        for refused in [
            &[("size", "0")][..],
            &[("size", "201")],
            &[("after", "42")],
            &[("after", "x.42")],
            &[("after", "1765700000123456.0")],
            &[("after", "1765700000123456.x")],
            &[("after", "1.1"), ("after", "2.2")],
            &[("before", "9")],
        ] {
            assert_eq!(queue_asked(refused), None, "{refused:?}");
        }
    }

    #[test]
    fn a_queue_page_cut_names_the_mark_of_the_last_row_only_when_more_rows_follow() {
        let page = QueuePage {
            after: None,
            size: 2,
        };
        let rows = vec![mark(1, 7), mark(1, 9), mark(2, 3)];

        let cut = page.cut(rows.clone(), |row| *row);
        assert_eq!(cut.items, rows[..2].to_vec());
        assert_eq!(cut.next_after.as_deref(), Some("1.9"));
        assert_eq!(
            QueuePage::asked(&[("after".to_owned(), "1.9".to_owned())])
                .ok()
                .and_then(|page| page.after),
            Some(mark(1, 9))
        );
        assert_eq!(page.cut(rows[..2].to_vec(), |row| *row).next_after, None);
    }

    #[test]
    fn a_queue_page_marks_a_row_by_a_uuid_or_by_a_key_as_well_as_by_a_number() {
        let query = |after: &str| vec![("after".to_owned(), after.to_owned())];
        let since = OffsetDateTime::from_unix_timestamp_nanos(1_000).unwrap();
        let uuid = Uuid::parse_str("0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b").unwrap();

        let by_uuid: QueuePage<Uuid> =
            QueuePage::asked(&query("1.0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b")).unwrap();
        assert_eq!(by_uuid.after, Some(Mark { since, id: uuid }));
        let by_key: QueuePage<String> = QueuePage::asked(&query("1.top-up.7")).unwrap();
        assert_eq!(
            by_key.after,
            Some(Mark {
                since,
                id: "top-up.7".to_owned()
            })
        );
        assert_eq!(
            by_key
                .cut(vec!["a", "b"], |row| Mark {
                    since,
                    id: (*row).to_owned()
                })
                .next_after,
            None
        );
        let one = QueuePage::<String> {
            after: None,
            size: 1,
        };
        assert_eq!(
            one.cut(vec!["top-up.7", "b"], |row| Mark {
                since,
                id: (*row).to_owned()
            })
            .next_after
            .as_deref(),
            Some("1.top-up.7")
        );
        for refused in [
            "1.not-a-uuid",
            "1.",
            "x.0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b",
        ] {
            assert!(
                QueuePage::<Uuid>::asked(&query(refused)).is_err(),
                "{refused}"
            );
        }
        for refused in ["1.", "x.top-up"] {
            assert!(
                QueuePage::<String>::asked(&query(refused)).is_err(),
                "{refused}"
            );
        }
    }

    #[test]
    fn a_request_without_size_before_or_after_sends_no_page() {
        let sent = |pairs: &[(&str, &str)]| -> Vec<(String, String)> {
            pairs
                .iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                .collect()
        };
        assert!(sends_no_page(&sent(&[("state", "all")])));
        for paged in ["size", "before", "after"] {
            assert!(!sends_no_page(&sent(&[(paged, "1")])), "{paged}");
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

    #[test]
    fn a_history_page_starts_before_a_mark_it_answered_and_refuses_after() {
        let query = |pairs: &[(&str, &str)]| -> Vec<(String, String)> {
            pairs
                .iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                .collect()
        };
        let since = OffsetDateTime::from_unix_timestamp_nanos(5_000).unwrap();
        assert_eq!(
            HistoryPage::<String>::asked(&query(&[])).unwrap(),
            HistoryPage {
                before: None,
                size: 50
            }
        );
        assert_eq!(
            HistoryPage::<String>::asked(&query(&[("before", "5.top-up-1"), ("size", "200")]))
                .unwrap(),
            HistoryPage {
                before: Some(Mark {
                    since,
                    id: "top-up-1".to_owned()
                }),
                size: 200
            }
        );
        for refused in [
            &[("size", "0")][..],
            &[("size", "201")],
            &[("before", "5")],
            &[("before", "x.1")],
            &[("before", "5.1"), ("before", "6.1")],
            &[("after", "5.1")],
        ] {
            assert!(
                HistoryPage::<i64>::asked(&query(refused)).is_err(),
                "{refused:?}"
            );
        }
        let page = HistoryPage::<i64> {
            before: None,
            size: 2,
        };
        let row = |id: i64| Mark { since, id };
        let listed = page.cut(vec![row(3), row(2), row(1)], |mark| *mark);
        assert_eq!(listed.items, vec![row(3), row(2)]);
        assert_eq!(listed.next_before.as_deref(), Some("5.2"));
        assert_eq!(
            page.cut(vec![row(3), row(2)], |mark| *mark).next_before,
            None
        );
    }
}
