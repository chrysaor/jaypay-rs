use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

struct Session {
    process: Child,
    output: BufReader<ChildStdout>,
    id: String,
    sha: String,
}

impl Session {
    fn start() -> Self {
        let mut process = Command::new(env!("CARGO_BIN_EXE_jaypay-knowledge-baseline"))
            .env_clear()
            .arg("review")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut output = BufReader::new(process.stdout.take().unwrap());
        let mut first = String::new();
        output.read_line(&mut first).unwrap();
        let words = first.split_whitespace().collect::<Vec<_>>();
        assert_eq!(words[0], "Draft");
        let head = Command::new("git")
            .env_clear()
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap();
        assert!(head.status.success());
        assert_eq!(words[2], String::from_utf8(head.stdout).unwrap().trim());
        Self {
            process,
            output,
            id: words[1].to_owned(),
            sha: words[2].to_owned(),
        }
    }

    fn check(&mut self, command: &str, expected: &str) {
        writeln!(self.process.stdin.as_mut().unwrap(), "{command}").unwrap();
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        assert_eq!(line.trim(), expected);
    }

    fn finish(self) -> String {
        let result = self.process.wait_with_output().unwrap();
        assert!(result.status.success());
        String::from_utf8(result.stderr).unwrap()
    }
}

fn expiry() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 600
}

#[test]
fn a_session_requires_the_reviewed_git_commit_and_checks_every_read() {
    let mut app = Session::start();
    let id = app.id.clone();
    let sha = app.sha.clone();
    let expires = expiry();
    let hit = format!(
        "Result {id} https://github.com/chrysaor/jaypay-rs/blob/{sha}/docs/runbooks/wallet-top-ups.md#a-top-up-waits-for-a-person https://github.com/chrysaor/jaypay-rs/blob/{sha}/docs/flow-states.md#review-of-a-top-up-of-wallet-service"
    );
    let register = format!("register {id} {sha}");
    let open = format!("open reader {id}");
    let question = "search reader refundSafety UNKNOWN";
    app.check(&format!("approve author {id} {sha} {expires}"), "Denied");
    app.check(&format!("approve reviewer {id} wrong {expires}"), "Denied");
    app.check(&format!("approve reviewer {id} {sha} 0"), "Denied");
    app.check("grant reader", "Granted");
    let start = Instant::now();
    app.check(&format!("approve reviewer {id} {sha} {expires}"), "Pending");
    app.check(question, "Denied");
    app.check(&format!("register {id} wrong"), "Denied");
    app.check(&register, "Registered");
    app.check(question, &hit);
    println!(
        "Approval through first search including a failed registration: {:?}",
        start.elapsed()
    );
    app.check(&register, "Registered");
    for guide in [
        include_str!("../../../docs/guides/wallet-review.en.md"),
        include_str!("../../../docs/guides/wallet-review.ja.md"),
        include_str!("../../../docs/guides/wallet-review.ko.md"),
    ] {
        let example = guide
            .split_once("```text\n")
            .unwrap()
            .1
            .lines()
            .next()
            .unwrap();
        app.check(&format!("search reader {example}"), &hit);
    }
    app.check("search reader UNKNOWN", "Denied");
    app.check("search visitor refundSafety UNKNOWN", "Denied");
    app.check("revoke reader", "Revoked");
    app.check(&open, "Denied");
    app.check("grant reader", "Granted");
    app.check(&open, &hit);
    app.check(&format!("withdraw reviewer {id}"), "Withdrawn");
    app.check(&register, "Denied");
    app.check(&format!("edit author {id}"), "Denied");
    app.check(question, "Denied");
    app.check(&open, "Denied");
    let audit = app.finish();
    assert!(audit.contains("reviewer approve Pending"));
    assert!(audit.contains("reviewer withdraw Withdrawn"));
    assert!(!audit.contains("UNKNOWN"));
}

#[test]
fn a_crash_cannot_replay_approval_or_registration_in_a_new_session() {
    let mut first = Session::start();
    let approve = format!("approve reviewer {} {} {}", first.id, first.sha, expiry());
    let register = format!("register {} {}", first.id, first.sha);
    first.check(&approve, "Pending");
    first.process.kill().unwrap();
    first.process.wait().unwrap();
    let mut next = Session::start();
    next.check(&approve, "Denied");
    next.check(&register, "Denied");
    next.check("grant reader", "Granted");
    next.check("search reader refundSafety UNKNOWN", "Denied");
    next.finish();
}

#[test]
fn stale_jobs_and_wrong_commits_keep_their_audit_event_without_the_supplied_values() {
    let mut app = Session::start();
    let id = app.id.clone();
    let sha = app.sha.clone();
    let current = format!("{}.2", id.strip_suffix(".1").unwrap());
    app.check(
        &format!("edit author {id}"),
        &format!("Draft {current} {sha}"),
    );
    app.check(&format!("register {id} {sha}"), "Denied");
    app.check(
        &format!("approve reviewer {current} injected-commit {}", expiry()),
        "Denied",
    );
    app.check(&format!("register injected-id {sha}"), "Denied");
    let audit = app.finish();
    assert!(audit.contains("worker register Denied stale-revision"));
    assert!(audit.contains("reviewer approve Denied wrong-commit"));
    assert!(!audit.contains("injected"));
    assert!(!audit.contains("unknown request"));
}
