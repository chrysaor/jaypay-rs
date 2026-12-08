use std::{
    convert::Infallible,
    pin::Pin,
    task::{Context, Poll},
};

use axum::body::Bytes;
use hyper::body::{Body, Frame};
use serde_json::Value;

pub const BYTE_ORDER_MARK: &str = "\u{feff}";
const STARTS_A_FORMULA: [char; 6] = ['=', '+', '-', '@', '\t', '\r'];
const NEEDS_QUOTES: [char; 4] = [',', '"', '\n', '\r'];
const LINES_IN_A_FRAME: usize = 500;

fn written(text: &str, guarded: bool) -> String {
    let guard = if guarded && text.starts_with(STARTS_A_FORMULA) {
        "'"
    } else {
        ""
    };
    if text.contains(NEEDS_QUOTES) {
        format!("\"{guard}{}\"", text.replace('"', "\"\""))
    } else {
        format!("{guard}{text}")
    }
}

pub fn cell(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::Bool(_) | Value::Number(_) => value.to_string(),
        Value::String(text) => written(text, true),
        Value::Array(_) | Value::Object(_) => written(&value.to_string(), true),
    }
}

pub fn header(columns: &[&str]) -> String {
    let mut line = columns.join(",");
    line.push_str("\r\n");
    line
}

pub fn line(columns: &[&str], row: &Value) -> String {
    let mut line = columns
        .iter()
        .map(|column| row.get(column).map(cell).unwrap_or_default())
        .collect::<Vec<_>>()
        .join(",");
    line.push_str("\r\n");
    line
}

pub struct Lines(Box<dyn Iterator<Item = String> + Send>);

impl Lines {
    pub fn new(lines: impl Iterator<Item = String> + Send + 'static) -> Self {
        Self(Box::new(lines))
    }
}

impl Body for Lines {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        let frame: String = self.0.by_ref().take(LINES_IN_A_FRAME).collect();
        Poll::Ready((!frame.is_empty()).then(|| Ok(Frame::data(Bytes::from(frame)))))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_text_that_starts_like_a_formula_gets_a_quote_in_front_and_a_number_stays_a_number() {
        for start in ["=1+1", "+1", "-1", "@SUM(A1)", "\t=1", "\r=1"] {
            let written = cell(&json!(start));
            assert!(
                written.trim_start_matches('"').starts_with('\''),
                "{written}"
            );
        }
        assert_eq!(cell(&json!("=1+1")), "'=1+1");
        assert_eq!(cell(&json!(-19400)), "-19400");
        assert_eq!(cell(&json!(9700)), "9700");
        assert_eq!(cell(&json!("9=9")), "9=9");
        assert_eq!(cell(&json!("10••••42")), "10••••42");
    }

    #[test]
    fn a_text_with_a_comma_a_quote_or_a_line_break_is_quoted() {
        assert_eq!(cell(&json!("a,b")), "\"a,b\"");
        assert_eq!(cell(&json!("say \"hi\"")), "\"say \"\"hi\"\"\"");
        assert_eq!(cell(&json!("one\ntwo")), "\"one\ntwo\"");
        assert_eq!(cell(&json!("=A1,\"x\"")), "\"'=A1,\"\"x\"\"\"");
    }

    #[test]
    fn nothing_is_an_empty_cell_and_a_nested_value_is_its_json() {
        assert_eq!(cell(&Value::Null), "");
        assert_eq!(cell(&json!(true)), "true");
        assert_eq!(cell(&json!({"payoutId": 1})), "\"{\"\"payoutId\"\":1}\"");
        assert_eq!(cell(&json!([])), "[]");
    }

    #[test]
    fn a_line_holds_the_columns_in_their_order_and_ends_like_rfc_4180() {
        let row = json!({"b": 2, "a": "x", "c": null});
        assert_eq!(header(&["a", "b", "c"]), "a,b,c\r\n");
        assert_eq!(line(&["a", "b", "c", "d"], &row), "x,2,,\r\n");
    }

    #[test]
    fn the_lines_leave_in_frames_until_none_is_left() {
        let mut lines = Lines::new((0..1200).map(|number| format!("{number}\r\n")));
        let waker = std::task::Waker::noop();
        let mut context = Context::from_waker(waker);
        let mut frames = Vec::new();
        while let Poll::Ready(Some(Ok(frame))) = Pin::new(&mut lines).poll_frame(&mut context) {
            frames.push(frame.into_data().unwrap());
        }
        assert_eq!(frames.len(), 3);
        let text: String = frames
            .iter()
            .map(|frame| std::str::from_utf8(frame).unwrap())
            .collect();
        assert_eq!(text.lines().count(), 1200);
        assert!(text.ends_with("1199\r\n"));
    }
}
