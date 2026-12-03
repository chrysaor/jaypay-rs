use time::{Duration, OffsetDateTime, UtcOffset, format_description::well_known::Rfc3339};

pub fn text(at: OffsetDateTime) -> String {
    let nanos = at.nanosecond();
    let fraction = if nanos == 0 {
        String::new()
    } else if nanos.is_multiple_of(1_000_000) {
        format!(".{:03}", nanos / 1_000_000)
    } else if nanos.is_multiple_of(1_000) {
        format!(".{:06}", nanos / 1_000)
    } else {
        format!(".{nanos:09}")
    };
    written(at, &fraction)
}

pub fn text_in_millis(at: OffsetDateTime) -> String {
    written(at, &format!(".{:03}", at.nanosecond() / 1_000_000))
}

pub fn parse(text: &str) -> Option<OffsetDateTime> {
    OffsetDateTime::parse(text, &Rfc3339)
        .ok()
        .map(|at| at.to_offset(UtcOffset::UTC))
}

pub fn rounded_to_micros(at: OffsetDateTime) -> OffsetDateTime {
    let beyond = i64::from(at.nanosecond() % 1_000);
    let change = if beyond < 500 {
        -beyond
    } else {
        1_000 - beyond
    };
    at.checked_add(Duration::nanoseconds(change)).unwrap_or(at)
}

fn written(at: OffsetDateTime, fraction: &str) -> String {
    let at = at.to_offset(UtcOffset::UTC);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}{fraction}Z",
        at.year(),
        u8::from(at.month()),
        at.day(),
        at.hour(),
        at.minute(),
        at.second()
    )
}
