const FLOW: &str = include_str!("../../../../docs/flow-states.md");
const HEADING: &str = "### Review of a top-up of wallet-service";

fn cells(line: &str) -> Option<[&str; 4]> {
    let inner = line.strip_prefix('|')?.strip_suffix('|')?;
    let columns: Vec<_> = inner.split('|').map(str::trim).collect();
    if columns.iter().any(|value| value.is_empty()) {
        return None;
    }
    columns.try_into().ok()
}

fn split(document: &str) -> Option<(Vec<String>, Vec<String>)> {
    let mut lines = document.lines();
    lines.find(|line| *line == HEADING)?;
    if lines.clone().any(|line| line == HEADING) {
        return None;
    }
    let mut table = lines
        .take_while(|line| !line.starts_with('#'))
        .skip_while(|line| !line.starts_with('|'))
        .take_while(|line| !line.trim().is_empty());
    let headers = cells(table.next()?)?;
    if headers != ["State", "Row", "What moves it on", "What a person can do"]
        || cells(table.next()?)? != ["---"; 4]
    {
        return None;
    }
    let mut sentences = Vec::new();
    let mut rows = Vec::new();
    for line in table {
        let values = cells(line)?;
        let mut row = String::from(HEADING);
        for (label, value) in headers.into_iter().zip(values) {
            row.push_str(&format!("\n{label}: {value}"));
            sentences.extend(value.split(". ").map(str::to_owned));
        }
        rows.push(row);
    }
    (!rows.is_empty()).then_some((sentences, rows))
}

fn find<'a>(chunks: &'a [String], state: &str) -> &'a str {
    let marker = format!("`refundSafety` is `{state}`");
    let mut hits = chunks.iter().filter(|chunk| chunk.contains(&marker));
    let hit = hits.next().expect("missing state");
    assert!(hits.next().is_none(), "ambiguous state");
    hit
}

#[test]
fn compare_condition_and_action_in_one_result() {
    let (sentences, rows) = split(FLOW).expect("wallet review table");
    let cases = [
        ("UNKNOWN", "Ask the bank again", "REFUND_NOT_SETTLED"),
        ("CONFLICT", "No action", "REFUND_EVIDENCE_CONFLICTS"),
        (
            "ROLLBACK_COMPLETED",
            "Ask again or resolve",
            "REFUNDED_BY_THE_BANK",
        ),
        (
            "NEVER_REQUESTED",
            "once banking-service confirms",
            "ask the bank to refund",
        ),
        (
            "TERMINAL_NO_REFUND",
            "with the charge confirmed",
            "money went back another way",
        ),
    ];
    let count = cases.len();
    let mut totals = [0, 0];
    for (state, action, constraint) in cases {
        for (i, chunks) in [&sentences, &rows].iter().enumerate() {
            let hit = find(chunks, state);
            let complete = hit.contains(action) && hit.contains(constraint);
            totals[i] += usize::from(complete);
            println!(
                "{state} {} complete={complete} ({len} bytes)",
                ["sentence", "row"][i],
                len = hit.len()
            );
            if i == 1 {
                assert!(complete, "{state} lost its action or constraint");
                assert!(hit.contains(HEADING));
                assert!(hit.contains("What a person can do"));
                assert_eq!(hit.matches("`refundSafety` is").count(), 1);
            }
        }
    }
    println!(
        "Complete evidence in one match: sentence {}/{count}, row {}/{count}",
        totals[0], totals[1]
    );
}

#[test]
fn rejects_ambiguous_sections_and_broken_rows() {
    assert!(split("").is_none());
    assert!(split(&format!("{FLOW}\n{FLOW}")).is_none());
    assert!(split(&FLOW.replace("| Waits, refund not known |", "| extra | column |")).is_none());
}

#[test]
fn sentence_and_row_boundaries_are_distinct() {
    let sample = format!(
        "{HEADING}\n| State | Row | What moves it on | What a person can do |\n| --- | --- | --- | --- |\n| Waiting | Condition. Details | None | Check. Stop |\n\n## Other\n| Do not include |"
    );
    let (sentences, rows) = split(&sample).unwrap();
    assert_eq!(
        sentences,
        ["Waiting", "Condition", "Details", "None", "Check", "Stop"]
    );
    assert_eq!(
        rows,
        [format!(
            "{HEADING}\nState: Waiting\nRow: Condition. Details\nWhat moves it on: None\nWhat a person can do: Check. Stop"
        )]
    );
}
