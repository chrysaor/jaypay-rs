use jaypay_common::server::App;
use money_service::{adapter::web, cash_starts};

use super::*;

const ADMIN: &str = "admin";
const START: &str = "/ledger/cash-reconciliation/start";
const CORRECTED: &str = "FINAL_DAY_CORRECTED";
const RECOUNTED: &str = "START_NOT_THE_LEDGER";
const D6: &str = "2026-01-16";

struct Desk {
    service: String,
    client: reqwest::Client,
}

impl Desk {
    async fn read(&self) -> Value {
        let (status, view) = self.read_as(&[("x-jaypay-staff", "ada")]).await;
        assert_eq!(status, StatusCode::OK, "{view}");
        view
    }

    async fn read_as(&self, headers: &[(&str, &str)]) -> (StatusCode, Value) {
        let mut request = self.client.get(format!("{}{START}", self.service));
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let response = request.send().await.unwrap();
        (
            response.status(),
            response.json().await.unwrap_or(Value::Null),
        )
    }

    async fn asks_as(&self, headers: &[(&str, &str)], body: &Value) -> (StatusCode, Value) {
        let mut request = self
            .client
            .post(format!("{}{START}", self.service))
            .json(body);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let response = tokio::time::timeout(Duration::from_secs(60), request.send())
            .await
            .unwrap()
            .unwrap();
        (
            response.status(),
            response.json().await.unwrap_or(Value::Null),
        )
    }

    async fn asks_by(&self, staff: &str, role: &str, body: &Value) -> (StatusCode, Value) {
        self.asks_as(
            &[("x-jaypay-staff", staff), ("x-jaypay-staff-roles", role)],
            body,
        )
        .await
    }

    async fn asks(&self, body: &Value) -> (StatusCode, Value) {
        self.asks_by("ada", ADMIN, body).await
    }

    async fn refuses(&self, body: &Value, status: StatusCode, error: &str) {
        let (answered, answer) = self.asks(body).await;
        assert_eq!((answered, answer["error"].as_str()), (status, Some(error)));
    }
}

fn asking(generation: i32, stopped_for: &str, day: &str, listed_document: Option<&str>) -> Value {
    let mut body = json!({
        "requestId": Uuid::new_v4().to_string(),
        "generation": generation,
        "stoppedFor": stopped_for,
        "day": day,
        "reasonCode": "CONFIRMED_WITH_THE_OTHER_SIDE",
        "reason": "The bank confirmed the statement it issued again.",
        "reference": "ticket-4711",
    });
    if let Some(document) = listed_document {
        body["listedDocument"] = json!(document);
    }
    body
}

fn document(day: &str, sequence: i32) -> String {
    format!("{STATEMENT_SOURCE}/{ACCOUNT}/{day}/{sequence}")
}

#[derive(Debug, PartialEq, sqlx::FromRow)]
struct Kept {
    generation: i32,
    day: String,
    revision: i32,
    bank_close: i64,
    ledger: String,
    stopped: Option<String>,
}

impl Books {
    async fn desk(&self) -> Desk {
        let starts = cash_starts(
            self.database.pool().clone(),
            &self.settings,
            Metrics::default(),
            QUICK,
        )
        .unwrap();
        let served = App::with_database(
            web::cash_start_routes(Arc::new(starts)),
            Metrics::default(),
            self.database.clone(),
        );
        Desk {
            service: format!("http://{}", serve(served.service).await),
            client: reqwest::Client::new(),
        }
    }

    async fn starts(&self) -> Vec<Kept> {
        sqlx::query_as(
            "SELECT generation, statement_day::text AS day, revision, bank_close, \
               concat_ws(' ', basis_id, ledger_balance, ledger_cut_off, ledger_watermark, walk_from) \
                 AS ledger, \
               concat_ws(' ', stopped_for, stopped_day, stopped_document, staff, reason_code, \
                 reference) AS stopped \
             FROM cash_genesis ORDER BY generation",
        )
        .fetch_all(self.database.pool())
        .await
        .unwrap()
    }

    async fn pinned_under(&self, generation: i32) -> Vec<(String, i32)> {
        sqlx::query_as(
            "SELECT statement_day::text, revision FROM cash_statement_pin WHERE generation = $1 \
             ORDER BY statement_day, revision",
        )
        .bind(generation)
        .fetch_all(self.database.pool())
        .await
        .unwrap()
    }

    async fn stopped_at_a_corrected(day: &str) -> (Self, CashPass, Desk) {
        let (books, pass) = Self::pinned_on(&[D1, D2, D3, D4, D5]).await;
        let days_after = (day_named(day).unwrap() - day_named(D0).unwrap()).whole_days();
        let opening = if days_after == 0 {
            0
        } else {
            OPENING + 200 * (days_after - 1)
        };
        books
            .bank
            .issue(day, 2, opening, &[OPENING + 50, -150, 300]);
        assert_eq!(
            pass.turn().await.unwrap(),
            Some(incomplete(0, Incomplete::FinalDayCorrected, Some(day)))
        );
        let desk = books.desk().await;
        (books, pass, desk)
    }
}

#[tokio::test]
async fn no_day_is_the_start_while_every_compared_day_is_still_watched() {
    let books = Books::listed_on(&[D1, D2]).await;
    let pass = books.pass(QUICK);

    for _ in 0..2 {
        assert_eq!(
            pass.turn().await.unwrap(),
            Some(incomplete(0, Incomplete::StartStillWatched, Some(D0)))
        );
        books.incomplete_for("START_STILL_WATCHED", Some(D0)).await;
    }
    assert!(books.starts().await.is_empty());
    assert!(books.pins().await.is_empty());
    let view = books.desk().await.read().await;
    assert_eq!(view["generation"], Value::Null);
    assert_eq!(view["incomplete"]["reason"], "START_STILL_WATCHED");
    assert_eq!(view["stopped"], Value::Null);
    assert_eq!(view["starts"], json!([]));

    books.bank.issue(D3, 1, OPENING + 400, &[300, -100]);
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(Looked::Whole { pinned: 3 })
    );
    assert_eq!(books.starts().await[0].day, D0);
}

#[tokio::test]
async fn the_start_is_the_newest_compared_day_the_bank_corrects_no_longer() {
    let books = Books::start().await;
    for day in [D0, D1, D2] {
        books.compared(day).await;
    }
    books.bank.issue(D0, 1, 0, &[OPENING]);
    books.bank.issue_days(&[D1, D2, D3, D4]);

    assert_eq!(
        books.pass(QUICK).turn().await.unwrap(),
        Some(Looked::Whole { pinned: 3 })
    );

    let starts = books.starts().await;
    assert_eq!(starts.len(), 1);
    assert_eq!(
        (starts[0].generation, starts[0].day.as_str()),
        (1, D1),
        "the newest compared day that is {} days before the newest named one",
        QUICK.watch.days + 1
    );
    assert_eq!(starts[0].stopped.as_deref(), Some(""));
    assert_eq!(
        books.pinned_under(1).await,
        [(D2.to_owned(), 1), (D3.to_owned(), 1), (D4.to_owned(), 1)]
    );
}

#[tokio::test]
async fn a_person_starts_again_at_the_day_before_the_corrected_one() {
    let (books, pass, desk) = Books::stopped_at_a_corrected(D2).await;
    let pins = books.pins().await;
    let first = books.starts().await;
    books.bank.issue(D6, 1, OPENING + 1000, &[300, -100]);
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(0, Incomplete::FinalDayCorrected, Some(D2)))
    );
    assert_eq!(books.pins().await, pins);

    let view = desk.read().await;
    assert_eq!(view["generation"], 1);
    assert_eq!(view["incomplete"]["reason"], CORRECTED);
    assert_eq!(view["incomplete"]["day"], D2);
    assert_eq!(
        view["stopped"],
        json!({
            "kept": { "revision": 1, "document": document(D2, 1), "closingBalance": OPENING + 400 },
            "listed": {
                "revision": 2,
                "document": document(D2, 2),
                "closingBalance": 2 * OPENING + 400,
                "listedAt": view["stopped"]["listed"]["listedAt"],
            },
            "newStartDay": D1,
        })
    );
    assert_eq!(view["starts"].as_array().unwrap().len(), 1);

    let body = asking(1, CORRECTED, D2, Some(&document(D2, 2)));
    let (status, made) = desk.asks(&body).await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    assert_eq!(
        (
            &made["generation"],
            &made["statementDay"],
            &made["revision"],
            &made["document"],
            &made["bankClose"],
            &made["staff"],
            &made["stoppedFor"],
            &made["stoppedDay"],
            &made["stoppedDocument"],
            &made["reference"],
        ),
        (
            &json!(2),
            &json!(D1),
            &json!(1),
            &json!(document(D1, 1)),
            &json!(OPENING + 200),
            &json!("ada"),
            &json!(CORRECTED),
            &json!(D2),
            &json!(document(D2, 2)),
            &json!("ticket-4711"),
        )
    );

    let starts = books.starts().await;
    assert_eq!(starts.len(), 2);
    assert_eq!(starts[0], first[0]);
    assert_eq!(starts[1].ledger, first[0].ledger);
    assert_eq!(books.pins().await, pins);
    assert_eq!(
        books.state().await.0.as_deref(),
        Some(CORRECTED),
        "the next look says how it goes on, not the request"
    );

    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(1, Incomplete::ChainNotVerified, Some(D3)))
    );
    let mut closing = 2 * OPENING + 400;
    for day in [D3, D4, D5, D6] {
        closing = books.bank.issue(day, 2, closing, &[300, -100]);
    }
    let mut looked = pass.turn().await.unwrap();
    for _ in 0..3 {
        if matches!(looked, Some(Looked::Whole { pinned: 0 })) {
            break;
        }
        assert!(matches!(looked, Some(Looked::Whole { .. })), "{looked:?}");
        looked = pass.turn().await.unwrap();
    }
    assert_eq!(looked, Some(Looked::Whole { pinned: 0 }));
    assert_eq!(books.state().await, (None, None, false, false));
    assert_eq!(books.pinned_under(1).await.len(), pins.len());
    assert_eq!(
        books.pinned_under(2).await,
        [D2, D3, D4, D5, D6].map(|day| (day.to_owned(), 2))
    );
    assert_eq!(desk.read().await["starts"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn a_person_takes_the_bank_s_correction_of_the_start() {
    let (books, pass) = Books::pinned_on(&[D1]).await;
    books.bank.issue(D0, 2, 0, &[OPENING - 5, 5]);
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(0, Incomplete::FinalDayCorrected, Some(D0)))
    );
    books.incomplete_for(CORRECTED, Some(D0)).await;
    assert_eq!(books.pins().await, [first_pin(D1, 0)]);
    let desk = books.desk().await;
    let first = books.starts().await;
    assert_eq!(desk.read().await["stopped"]["newStartDay"], D0);

    let (status, made) = desk
        .asks(&asking(1, CORRECTED, D0, Some(&document(D0, 2))))
        .await;

    assert_eq!(status, StatusCode::CREATED, "{made}");
    let starts = books.starts().await;
    assert_eq!(starts[0], first[0]);
    assert_eq!(
        (
            starts[1].generation,
            starts[1].day.as_str(),
            starts[1].revision
        ),
        (2, D0, 2)
    );
    assert_eq!(starts[1].ledger, first[0].ledger);
    assert_eq!(
        books
            .text("SELECT document FROM cash_genesis WHERE generation = 2")
            .await,
        Some(document(D0, 2))
    );
    assert_eq!(
        books
            .counted("SELECT count(DISTINCT digest) FROM cash_genesis")
            .await,
        2
    );
    let view = desk.read().await;
    assert_eq!(view["incomplete"]["reason"], CORRECTED);
    assert_eq!(view["stopped"]["newStartDay"], Value::Null);
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(Looked::Whole { pinned: 0 })
    );
    assert_eq!(books.pins().await, [first_pin(D1, 0)]);
}

#[tokio::test]
async fn a_person_takes_the_recount_of_the_day_of_the_start() {
    let (books, pass) = Books::pinned_on(&[D1]).await;
    books
        .sql(&another_basis(
            "RECOUNT",
            "recount_work_id",
            7,
            0,
            "cut_off",
        ))
        .await;
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(0, Incomplete::StartNotTheLedger, Some(D0)))
    );
    let desk = books.desk().await;
    let first = books.starts().await;
    let kept = books
        .counted("SELECT ledger_balance FROM cash_genesis")
        .await;
    let view = desk.read().await;
    assert_eq!(
        view["stopped"],
        json!({ "kept": kept, "accepted": kept + 7, "sameBoundary": true })
    );

    desk.refuses(
        &asking(1, RECOUNTED, D1, None),
        StatusCode::CONFLICT,
        "PASS_NOT_STOPPED_THERE",
    )
    .await;
    let (status, made) = desk.asks(&asking(1, RECOUNTED, D0, None)).await;

    assert_eq!(status, StatusCode::CREATED, "{made}");
    assert_eq!(made["ledgerBalance"], kept + 7);
    assert_eq!(made.get("stoppedDocument"), None);
    let starts = books.starts().await;
    assert_eq!(starts[0], first[0]);
    assert_eq!(
        (
            starts[1].day.as_str(),
            starts[1].revision,
            starts[1].bank_close
        ),
        (D0, first[0].revision, first[0].bank_close)
    );
    assert_eq!(
        books
            .counted(
                "SELECT count(*) FROM cash_genesis first, cash_genesis second \
                 WHERE first.generation = 1 AND second.generation = 2 \
                   AND second.basis_id = (SELECT max(basis_id) FROM bank_balance_accepted_basis) \
                   AND second.basis_id <> first.basis_id \
                   AND second.ledger_balance = first.ledger_balance + 7 \
                   AND second.ledger_cut_off = first.ledger_cut_off \
                   AND second.ledger_watermark = first.ledger_watermark \
                   AND second.walk_from = first.walk_from AND second.digest = first.digest \
                   AND second.document = first.document AND second.listed_at = first.listed_at"
            )
            .await,
        1
    );
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(Looked::Whole { pinned: 0 })
    );
    desk.refuses(
        &asking(2, RECOUNTED, D0, None),
        StatusCode::CONFLICT,
        "PASS_NOT_STOPPED_THERE",
    )
    .await;
}

#[tokio::test]
async fn the_days_pinned_before_a_recount_was_taken_still_make_a_correction_wait_for_a_person() {
    let (books, pass) = Books::pinned_on(&[D1, D2, D3, D4, D5]).await;
    books
        .sql(&another_basis(
            "RECOUNT",
            "recount_work_id",
            7,
            0,
            "cut_off",
        ))
        .await;
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(0, Incomplete::StartNotTheLedger, Some(D0)))
    );
    let desk = books.desk().await;
    let (status, made) = desk.asks(&asking(1, RECOUNTED, D0, None)).await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    assert_eq!(books.pinned_under(2).await, Vec::<(String, i32)>::new());

    books.bank.issue(D1, 2, OPENING, &[OPENING + 50, -150, 300]);

    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(0, Incomplete::FinalDayCorrected, Some(D1)))
    );
    assert_eq!(desk.read().await["stopped"]["newStartDay"], D0);
    assert_eq!(books.pinned_under(2).await, Vec::<(String, i32)>::new());
}

#[tokio::test]
async fn a_recount_up_to_another_place_of_the_ledger_is_not_taken_as_a_start() {
    let (books, pass) = Books::pinned_on(&[D1]).await;
    books
        .sql(&another_basis(
            "RECOUNT",
            "recount_work_id",
            7,
            0,
            "cut_off + interval '1 second'",
        ))
        .await;
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(0, Incomplete::StartNotTheLedger, Some(D0)))
    );
    let desk = books.desk().await;
    assert_eq!(desk.read().await["stopped"]["sameBoundary"], false);

    desk.refuses(
        &asking(1, RECOUNTED, D0, None),
        StatusCode::CONFLICT,
        "START_BOUNDARY_MOVED",
    )
    .await;
    assert_eq!(books.starts().await.len(), 1);
}

#[tokio::test]
async fn a_recount_up_to_another_place_that_counts_the_same_balance_still_stops_the_pass() {
    let (books, pass) = Books::pinned_on(&[D1]).await;
    books
        .sql(&another_basis(
            "RECOUNT",
            "recount_work_id",
            0,
            0,
            "cut_off + interval '1 second'",
        ))
        .await;

    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(0, Incomplete::StartNotTheLedger, Some(D0)))
    );
    let desk = books.desk().await;
    let kept = books
        .counted("SELECT ledger_balance FROM cash_genesis")
        .await;
    assert_eq!(
        desk.read().await["stopped"],
        json!({ "kept": kept, "accepted": kept, "sameBoundary": false })
    );
    desk.refuses(
        &asking(1, RECOUNTED, D0, None),
        StatusCode::CONFLICT,
        "START_BOUNDARY_MOVED",
    )
    .await;
}

#[tokio::test]
async fn the_ledger_side_of_a_later_start_is_still_the_day_it_was_counted_on() {
    let (books, pass, desk) = Books::stopped_at_a_corrected(D2).await;
    let (status, _) = desk
        .asks(&asking(1, CORRECTED, D2, Some(&document(D2, 2))))
        .await;
    assert_eq!(status, StatusCode::CREATED);
    books.compared(D1).await;
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(1, Incomplete::ChainNotVerified, Some(D3)))
    );

    books
        .sql(&another_basis(
            "RECOUNT",
            "recount_work_id",
            7,
            0,
            "cut_off",
        ))
        .await;

    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(0, Incomplete::StartNotTheLedger, Some(D0)))
    );
    assert_eq!(books.starts().await[1].day, D1);
    let (status, made) = desk.asks(&asking(2, RECOUNTED, D0, None)).await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    assert_eq!(
        (&made["generation"], &made["statementDay"]),
        (&json!(3), &json!(D1))
    );
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(0, Incomplete::ChainNotVerified, Some(D3)))
    );
}

#[tokio::test]
async fn a_start_is_refused_when_the_bank_issued_the_day_again_since_it_was_read() {
    let (books, _, desk) = Books::stopped_at_a_corrected(D2).await;
    let read = desk.read().await["stopped"]["listed"]["document"]
        .as_str()
        .unwrap()
        .to_owned();
    books.bank.issue(D2, 3, OPENING + 200, &[300, -90]);

    desk.refuses(
        &asking(1, CORRECTED, D2, Some(&read)),
        StatusCode::CONFLICT,
        "START_CHANGED",
    )
    .await;

    assert_eq!(books.starts().await.len(), 1);
    let (status, _) = desk
        .asks(&asking(1, CORRECTED, D2, Some(&document(D2, 3))))
        .await;
    assert_eq!(status, StatusCode::CREATED);
}

#[tokio::test]
async fn a_start_is_refused_until_the_pass_itself_named_the_corrected_day() {
    let (books, pass) = Books::pinned_on(&[D1, D2, D3, D4, D5]).await;
    let desk = books.desk().await;
    books.bank.issue(D1, 2, OPENING, &[OPENING + 50, -150, 300]);
    let asked = asking(1, CORRECTED, D1, Some(&document(D1, 2)));

    desk.refuses(&asked, StatusCode::CONFLICT, "PASS_NOT_STOPPED_THERE")
        .await;

    assert_eq!(books.starts().await.len(), 1);
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(0, Incomplete::FinalDayCorrected, Some(D1)))
    );
    let (status, made) = desk.asks(&asked).await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
}

#[tokio::test]
async fn a_start_is_refused_at_a_later_corrected_day_than_the_one_the_pass_named() {
    let (books, _, desk) = Books::stopped_at_a_corrected(D1).await;
    books
        .bank
        .issue(D2, 2, OPENING + 200, &[OPENING + 50, -150, 300]);

    desk.refuses(
        &asking(1, CORRECTED, D2, Some(&document(D2, 2))),
        StatusCode::CONFLICT,
        "PASS_NOT_STOPPED_THERE",
    )
    .await;

    assert_eq!(books.starts().await.len(), 1);
}

#[tokio::test]
async fn two_people_starting_at_once_make_one_start() {
    let (books, _, desk) = Books::stopped_at_a_corrected(D2).await;
    let desk = Arc::new(desk);
    let owner = books.postgres.owner().await;
    let mut held = owner.pool().begin().await.unwrap();
    sqlx::query("SELECT 1 FROM cash_pass FOR UPDATE")
        .execute(&mut *held)
        .await
        .unwrap();
    let asked: Vec<_> = ["ada", "grace"]
        .into_iter()
        .map(|staff| {
            let desk = desk.clone();
            let body = asking(1, CORRECTED, D2, Some(&document(D2, 2)));
            tokio::spawn(async move { desk.asks_by(staff, ADMIN, &body).await })
        })
        .collect();
    tokio::time::timeout(Duration::from_secs(30), async {
        while books
            .counted(
                "SELECT count(*) FROM pg_stat_activity WHERE wait_event_type = 'Lock' \
                 AND query LIKE '%FROM cash_pass FOR UPDATE%'",
            )
            .await
            < 2
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("both requests wait for the row of the pass");
    assert_eq!(books.starts().await.len(), 1);

    held.commit().await.unwrap();

    let mut answers = Vec::new();
    for asked in asked {
        let (status, answer) = asked.await.unwrap();
        answers.push((status, answer["error"].as_str().map(str::to_owned)));
    }
    answers.sort();
    assert_eq!(
        answers,
        [
            (StatusCode::CREATED, None),
            (StatusCode::CONFLICT, Some("START_CHANGED".to_owned())),
        ]
    );
    assert_eq!(books.starts().await.len(), 2);
}

#[tokio::test]
async fn a_start_asked_while_the_pass_holds_its_row_is_told_to_ask_again() {
    let (books, pass, desk) = Books::stopped_at_a_corrected(D2).await;
    let owner = books.postgres.owner().await;
    let mut held = owner.pool().begin().await.unwrap();
    sqlx::query("SELECT 1 FROM cash_pass FOR UPDATE")
        .execute(&mut *held)
        .await
        .unwrap();
    let body = asking(1, CORRECTED, D2, Some(&document(D2, 2)));
    let asked_at = std::time::Instant::now();

    let (status, answer) = desk.asks(&body).await;

    assert_eq!(
        (status, answer["error"].as_str()),
        (StatusCode::SERVICE_UNAVAILABLE, Some("RECORD_BUSY")),
        "{answer}"
    );
    assert!(asked_at.elapsed() < QUICK.a_step_takes_at_most);
    assert_eq!(books.starts().await.len(), 1);

    held.rollback().await.unwrap();
    let (status, made) = desk.asks(&body).await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    assert_eq!(books.starts().await.len(), 2);
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(1, Incomplete::ChainNotVerified, Some(D3)))
    );
}

#[tokio::test]
async fn a_look_that_ends_after_a_new_start_was_set_leaves_the_next_look_to_go_on() {
    let (books, pass, desk) = Books::stopped_at_a_corrected(D2).await;
    let pins = books.pins().await;
    books.bank.forget_what_was_asked();
    let let_go = books.bank.holds("issues".to_owned());
    let looking = tokio::spawn(async move {
        let looked = pass.turn().await.unwrap();
        (pass, looked)
    });
    books.bank.is_asked("issues").await;
    books.bank.state().held_at = None;

    let (status, made) = desk
        .asks(&asking(1, CORRECTED, D2, Some(&document(D2, 2))))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    assert_eq!(
        (&made["generation"], &made["statementDay"]),
        (&json!(2), &json!(D1))
    );
    let_go.add_permits(100);

    let (pass, looked) = tokio::time::timeout(Duration::from_secs(60), looking)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        looked,
        Some(incomplete(0, Incomplete::FinalDayCorrected, Some(D2)))
    );
    assert_eq!(books.pins().await, pins);
    assert_eq!(
        books.state().await,
        (Some(CORRECTED.to_owned()), Some(D2.to_owned()), true, false)
    );
    let view = desk.read().await;
    assert_eq!(view["generation"], 2);
    assert_eq!(view["stopped"]["newStartDay"], Value::Null);
    desk.refuses(
        &asking(2, CORRECTED, D2, Some(&document(D2, 2))),
        StatusCode::CONFLICT,
        "PASS_NOT_STOPPED_THERE",
    )
    .await;
    assert_eq!(books.starts().await.len(), 2);

    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(1, Incomplete::ChainNotVerified, Some(D3)))
    );
    assert_eq!(books.pinned_under(2).await, [(D2.to_owned(), 2)]);
}

#[tokio::test]
async fn a_start_asked_twice_is_one_start() {
    let (books, pass, desk) = Books::stopped_at_a_corrected(D2).await;
    let body = asking(1, CORRECTED, D2, Some(&document(D2, 2)));
    let (status, made) = desk.asks(&body).await;
    assert_eq!(status, StatusCode::CREATED);

    assert_eq!(desk.asks(&body).await, (StatusCode::OK, made.clone()));
    pass.turn().await.unwrap();
    assert_eq!(desk.asks(&body).await, (StatusCode::OK, made));

    let mut another = body.clone();
    another["reason"] = json!("Another reason.");
    desk.refuses(&another, StatusCode::CONFLICT, "REQUEST_ID_REUSED")
        .await;
    let mut another = body.clone();
    another["generation"] = json!(2);
    desk.refuses(&another, StatusCode::CONFLICT, "REQUEST_ID_REUSED")
        .await;
    let (status, answer) = desk.asks_by("grace", ADMIN, &body).await;
    assert_eq!(
        (status, answer["error"].as_str()),
        (StatusCode::CONFLICT, Some("REQUEST_ID_REUSED"))
    );
    assert_eq!(books.starts().await.len(), 2);
}

#[tokio::test]
async fn a_start_is_refused_when_the_pass_is_not_stopped_there() {
    let (books, pass) = Books::pinned_on(&[D1]).await;
    let desk = books.desk().await;
    assert_eq!(desk.read().await["stopped"], Value::Null);
    desk.refuses(
        &asking(1, CORRECTED, D1, Some(&document(D1, 1))),
        StatusCode::CONFLICT,
        "PASS_NOT_STOPPED_THERE",
    )
    .await;
    desk.refuses(
        &asking(1, RECOUNTED, D0, None),
        StatusCode::CONFLICT,
        "PASS_NOT_STOPPED_THERE",
    )
    .await;
    drop(pass);

    let (books, pass, desk) = Books::stopped_at_a_corrected(D2).await;
    desk.refuses(
        &asking(1, CORRECTED, D3, Some(&document(D2, 2))),
        StatusCode::CONFLICT,
        "PASS_NOT_STOPPED_THERE",
    )
    .await;
    desk.refuses(
        &asking(2, CORRECTED, D2, Some(&document(D2, 2))),
        StatusCode::CONFLICT,
        "START_CHANGED",
    )
    .await;
    books.bank.issue(D2, 1, OPENING + 200, &[300, -100]);
    desk.refuses(
        &asking(1, CORRECTED, D2, Some(&document(D2, 1))),
        StatusCode::CONFLICT,
        "PASS_NOT_STOPPED_THERE",
    )
    .await;
    books.bank.state().listed.remove(D2);
    desk.refuses(
        &asking(1, CORRECTED, D2, Some(&document(D2, 2))),
        StatusCode::CONFLICT,
        "PASS_NOT_STOPPED_THERE",
    )
    .await;
    assert_eq!(books.starts().await.len(), 1);

    books
        .bank
        .issue(D2, 2, OPENING + 200, &[OPENING + 50, -150, 300]);
    let (status, _) = desk
        .asks(&asking(1, CORRECTED, D2, Some(&document(D2, 2))))
        .await;
    assert_eq!(status, StatusCode::CREATED);
    books.incomplete_for(CORRECTED, Some(D2)).await;
    desk.refuses(
        &asking(2, CORRECTED, D2, Some(&document(D2, 2))),
        StatusCode::CONFLICT,
        "PASS_NOT_STOPPED_THERE",
    )
    .await;
    assert_eq!(desk.read().await["stopped"]["newStartDay"], Value::Null);
    assert_eq!(books.starts().await.len(), 2);
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(1, Incomplete::ChainNotVerified, Some(D3)))
    );
}

#[tokio::test]
async fn a_start_waits_for_banking_to_list_the_day() {
    let (books, _, desk) = Books::stopped_at_a_corrected(D2).await;
    books.bank.state().silent = true;

    let view = desk.read().await;
    assert_eq!(view["stopped"]["listed"], Value::Null);
    assert_eq!(view["stopped"]["kept"]["revision"], 1);
    desk.refuses(
        &asking(1, CORRECTED, D2, Some(&document(D2, 2))),
        StatusCode::SERVICE_UNAVAILABLE,
        "STATEMENTS_NOT_LISTED",
    )
    .await;
    assert_eq!(books.starts().await.len(), 1);
}

#[tokio::test]
async fn a_pin_planned_under_an_older_start_is_not_written() {
    let (books, pass, desk) = Books::stopped_at_a_corrected(D1).await;
    books.bank.issue(D1, 1, OPENING, &[300, -100]);
    books.bank.issue(D6, 1, OPENING + 1000, &[300, -100]);
    let pins = books.pins().await;
    let let_go = books.bank.holds("head 2026-01-16".to_owned());
    let looking = tokio::spawn(async move {
        let looked = pass.turn().await.unwrap();
        (pass, looked)
    });
    books.bank.is_asked("head 2026-01-16").await;
    assert_eq!(
        books.state().await,
        (Some(CORRECTED.to_owned()), Some(D1.to_owned()), true, true)
    );

    books.bank.issue(D1, 2, OPENING, &[OPENING + 50, -150, 300]);
    let (status, made) = desk
        .asks(&asking(1, CORRECTED, D1, Some(&document(D1, 2))))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    assert_eq!(
        (&made["generation"], &made["statementDay"]),
        (&json!(2), &json!(D0))
    );
    let_go.add_permits(100);

    let (pass, looked) = tokio::time::timeout(Duration::from_secs(60), looking)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(looked, Some(Looked::Overtaken));
    assert_eq!(books.pins().await, pins);
    assert!(books.pinned_under(2).await.is_empty());

    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(1, Incomplete::ChainNotVerified, Some(D2)))
    );
    assert_eq!(books.pinned_under(2).await, [(D1.to_owned(), 2)]);
}

#[tokio::test]
async fn only_an_admin_sets_a_new_start() {
    let (books, _, desk) = Books::stopped_at_a_corrected(D2).await;
    let body = asking(1, CORRECTED, D2, Some(&document(D2, 2)));

    for (headers, error) in [
        (
            vec![
                ("x-jaypay-staff", "ada"),
                ("x-jaypay-staff-roles", "operator"),
            ],
            "CASH_START_NOT_GRANTED",
        ),
        (vec![("x-jaypay-staff", "ada")], "CASH_START_NOT_GRANTED"),
        (
            vec![
                ("x-jaypay-staff", "ada"),
                ("x-jaypay-staff-roles", ADMIN),
                ("x-jaypay-service", "payment-service"),
            ],
            "CASH_START_NOT_GRANTED",
        ),
        (vec![("x-jaypay-staff-roles", ADMIN)], "STAFF_NOT_NAMED"),
        (vec![], "STAFF_NOT_NAMED"),
    ] {
        let (status, answer) = desk.asks_as(&headers, &body).await;
        assert_eq!(
            (status, answer["error"].as_str()),
            (StatusCode::FORBIDDEN, Some(error)),
            "{headers:?}"
        );
    }
    let (status, answer) = desk.read_as(&[]).await;
    assert_eq!(
        (status, answer["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("STAFF_NOT_NAMED"))
    );
    let (status, _) = desk
        .read_as(&[
            ("x-jaypay-staff", "ada"),
            ("x-jaypay-staff-roles", "viewer"),
        ])
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(books.starts().await.len(), 1);
}

#[tokio::test]
async fn a_new_start_names_what_it_takes_and_why() {
    let (books, _, desk) = Books::stopped_at_a_corrected(D2).await;
    let body = asking(1, CORRECTED, D2, Some(&document(D2, 2)));
    let with = |field: &str, value: Value| {
        let mut body = body.clone();
        body[field] = value;
        body
    };
    let without = |field: &str| {
        let mut body = body.clone();
        body.as_object_mut().unwrap().remove(field);
        body
    };

    for (body, error) in [
        (with("requestId", json!("not-a-uuid")), "INVALID_REQUEST_ID"),
        (without("requestId"), "INVALID_REQUEST_ID"),
        (with("generation", json!(0)), "INVALID_CASH_START"),
        (with("generation", json!("1")), "INVALID_CASH_START"),
        (without("generation"), "INVALID_CASH_START"),
        (
            with("stoppedFor", json!("CHAIN_NOT_VERIFIED")),
            "INVALID_CASH_START",
        ),
        (without("stoppedFor"), "INVALID_CASH_START"),
        (with("day", json!("2026-1-12")), "INVALID_CASH_START"),
        (without("day"), "INVALID_CASH_START"),
        (without("listedDocument"), "INVALID_CASH_START"),
        (with("listedDocument", json!(" ")), "INVALID_CASH_START"),
        (with("stoppedFor", json!(RECOUNTED)), "INVALID_CASH_START"),
        (without("reason"), "REVIEW_REASON_REQUIRED"),
        (
            with("reasonCode", json!("BECAUSE")),
            "REVIEW_REASON_CODE_UNKNOWN",
        ),
        (without("reference"), "REVIEW_REFERENCE_REQUIRED"),
        (with("reference", json!("  ")), "REVIEW_REFERENCE_REQUIRED"),
    ] {
        let (status, answer) = desk.asks(&body).await;
        assert_eq!(
            (status, answer["error"].as_str()),
            (StatusCode::BAD_REQUEST, Some(error)),
            "{body}"
        );
    }
    assert_eq!(books.starts().await.len(), 1);
}

#[tokio::test]
async fn a_new_start_leaves_what_was_paired() {
    let (books, pass) = Books::pinned_on(&[]).await;
    let mut closing = books.bank.issue_lines(
        D1,
        1,
        OPENING,
        &[(1, "recharge-a", 300), (2, "recharge-x", -100)],
    );
    for day in [D2, D3, D4, D5] {
        closing = books.bank.issue(day, 1, closing, &[300, -100]);
    }
    books
        .sql(&super::pairing::posting_of_a_top_up(
            "a",
            300,
            "2026-01-11T03:00:00Z",
        ))
        .await;
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(Looked::Whole { pinned: 5 })
    );
    books
        .bank
        .issue(D2, 2, OPENING + 200, &[OPENING + 50, -150, 300]);
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(0, Incomplete::FinalDayCorrected, Some(D2)))
    );
    let paired = || async {
        books
            .text(
                "SELECT string_agg(row, ',' ORDER BY row) FROM ( \
                   SELECT 'item ' || item_id || ' ' || xmin || ' ' || state \
                     || ' ' || (closed_at IS NULL) AS row FROM cash_item \
                   UNION ALL SELECT 'taken ' || statement_day || ' ' || xmin FROM cash_statement_taken \
                   UNION ALL SELECT 'match ' || request_id || ' ' || xmin FROM cash_allocation \
                   UNION ALL SELECT 'bank ' || request_id || ' ' || xmin FROM cash_allocation_bank \
                   UNION ALL SELECT 'place ' || coalesce(walked_to, '') || ' ' \
                     || coalesce(walked_incarnation::text, '') FROM cash_pass) written",
            )
            .await
            .unwrap()
    };
    let before = paired().await;
    assert!(before.contains("match recharge-a"), "{before}");

    let (status, made) = books
        .desk()
        .await
        .asks(&asking(1, CORRECTED, D2, Some(&document(D2, 2))))
        .await;

    assert_eq!(status, StatusCode::CREATED, "{made}");
    assert_eq!(paired().await, before);

    let matched = "SELECT count(*) FROM cash_allocation";
    let entries = "SELECT count(*) FROM cash_item WHERE side = 'LEDGER'";
    let (pairs, items) = (books.counted(matched).await, books.counted(entries).await);
    books
        .sql("UPDATE payout_control SET incarnation = gen_random_uuid()")
        .await;
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(1, Incomplete::ChainNotVerified, Some(D3)))
    );
    assert_eq!(
        books
            .counted(
                "SELECT count(*) FROM cash_pass, payout_control \
                 WHERE walked_incarnation = incarnation AND walked_to IS NOT NULL"
            )
            .await,
        1
    );
    assert_eq!(
        (books.counted(matched).await, books.counted(entries).await),
        (pairs, items)
    );
}

#[tokio::test]
async fn a_line_of_a_day_before_a_later_start_is_still_paired_with_its_entry() {
    let (books, pass) = Books::pinned_on(&[]).await;
    let mut closing = books
        .bank
        .issue_lines(D1, 1, OPENING, &[(1, "recharge-b", 300)]);
    for day in [D2, D3, D4, D5, D6] {
        closing = books.bank.issue(day, 1, closing, &[300, -100]);
    }
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(Looked::Whole { pinned: 6 })
    );
    books
        .bank
        .issue(D3, 2, OPENING + 500, &[OPENING + 50, -150, 300]);
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(0, Incomplete::FinalDayCorrected, Some(D3)))
    );
    let (status, made) = books
        .desk()
        .await
        .asks(&asking(1, CORRECTED, D3, Some(&document(D3, 2))))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    assert_eq!(made["statementDay"], D2);
    let matched = "SELECT count(*) FROM cash_allocation WHERE request_id = 'recharge-b'";
    assert_eq!(books.counted(matched).await, 0);

    books
        .sql(&super::pairing::posting_of_a_top_up(
            "b",
            300,
            "2026-01-11T03:00:00Z",
        ))
        .await;
    pass.turn().await.unwrap();

    assert_eq!(books.counted(matched).await, 1);
}

#[tokio::test]
async fn a_correction_of_a_later_start_goes_a_day_back_and_its_lines_are_taken_again() {
    let (books, pass) = Books::pinned_on(&[]).await;
    let mut closing = books.bank.issue(D1, 1, OPENING, &[300]);
    closing = books.bank.issue_lines(
        D2,
        1,
        closing,
        &[(1, "recharge-b", 300), (2, "recharge-x", -100)],
    );
    for day in [D3, D4, D5, D6] {
        closing = books.bank.issue(day, 1, closing, &[300, -100]);
    }
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(Looked::Whole { pinned: 6 })
    );
    books.bank.issue(D3, 2, OPENING + 500, &[250, -50]);
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(0, Incomplete::FinalDayCorrected, Some(D3)))
    );
    let desk = books.desk().await;
    let (status, made) = desk
        .asks(&asking(1, CORRECTED, D3, Some(&document(D3, 2))))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    assert_eq!(made["statementDay"], D2);
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(Looked::Whole { pinned: 1 })
    );

    books.bank.issue_lines(
        D2,
        2,
        OPENING + 300,
        &[(1, "recharge-b", 250), (2, "recharge-x", -50)],
    );
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(incomplete(0, Incomplete::FinalDayCorrected, Some(D2)))
    );
    assert_eq!(desk.read().await["stopped"]["newStartDay"], D1);
    let (status, made) = desk
        .asks(&asking(2, CORRECTED, D2, Some(&document(D2, 2))))
        .await;

    assert_eq!(status, StatusCode::CREATED, "{made}");
    assert_eq!(
        (&made["statementDay"], &made["revision"], &made["document"]),
        (&json!(D1), &json!(1), &json!(document(D1, 1)))
    );
    assert_eq!(
        pass.turn().await.unwrap(),
        Some(Looked::Whole { pinned: 1 })
    );
    assert_eq!(books.pinned_under(3).await, [(D2.to_owned(), 2)]);
    assert_eq!(
        books
            .text(
                "SELECT amount || ' of ' || statement_revision FROM cash_item \
                 WHERE side = 'BANK' AND request_id = 'recharge-b'"
            )
            .await
            .as_deref(),
        Some("250 of 2")
    );
    books
        .sql(&super::pairing::posting_of_a_top_up(
            "b",
            250,
            "2026-01-12T03:00:00Z",
        ))
        .await;
    pass.turn().await.unwrap();
    assert_eq!(
        books
            .counted("SELECT count(*) FROM cash_allocation WHERE request_id = 'recharge-b'")
            .await,
        1
    );
}

#[tokio::test]
async fn the_starts_are_only_added_to_and_only_the_first_names_no_person() {
    let (books, _) = Books::pinned_on(&[D1]).await;
    let refused = |sql: String| {
        let pool = books.database.pool().clone();
        async move {
            let error = sqlx::raw_sql(sqlx::AssertSqlSafe(sql.clone()))
                .execute(&pool)
                .await
                .expect_err(&sql);
            let error = error.as_database_error().expect(&sql);
            (
                error.code().unwrap_or_default().into_owned(),
                error.constraint().map(str::to_owned),
            )
        }
    };
    let start = |generation: &str, by: &str, stopped: &str| {
        format!(
            "INSERT INTO cash_genesis (generation, account, currency, source, statement_day, revision, \
               document, digest, bank_close, listed_at, basis_id, ledger_cut_off, ledger_watermark, \
               ledger_balance, walk_from, request_id, staff, reason_code, reason, reference, \
               stopped_for, stopped_day, stopped_document) \
             SELECT {generation}, account, currency, source, statement_day, revision, document, digest, \
               bank_close, listed_at, basis_id, ledger_cut_off, ledger_watermark, ledger_balance, \
               walk_from, {by}, {stopped} FROM cash_genesis WHERE generation = 1"
        )
    };
    let nobody = "NULL, NULL, NULL, NULL, NULL";
    let somebody = "gen_random_uuid(), 'ada', 'OTHER', 'a reason', 'a reference'";
    let denied = ("42501".to_owned(), None);
    let check = |constraint: &str| ("23514".to_owned(), Some(constraint.to_owned()));

    for change in [
        "UPDATE cash_genesis SET revision = revision",
        "DELETE FROM cash_genesis",
        "UPDATE cash_statement_pin SET generation = generation",
        "DELETE FROM cash_statement_pin",
    ] {
        assert_eq!(refused(change.to_owned()).await, denied, "{change}");
    }
    let by_a_person = "cash_genesis_after_the_first_is_set_by_a_person";
    let by_a_document = "cash_genesis_names_the_document_it_was_stopped_by";
    for (generation, by, stopped, constraint) in [
        ("2", nobody, "NULL, NULL, NULL", by_a_person),
        (
            "1",
            somebody,
            "'START_NOT_THE_LEDGER', statement_day, NULL",
            by_a_person,
        ),
        (
            "2",
            somebody,
            "'FINAL_DAY_CORRECTED', statement_day, NULL",
            by_a_document,
        ),
        (
            "2",
            somebody,
            "'START_NOT_THE_LEDGER', statement_day, 'a document'",
            by_a_document,
        ),
        (
            "2",
            somebody,
            "'FINAL_DAY_CORRECTED', statement_day + 2, 'a document'",
            by_a_document,
        ),
        (
            "0",
            somebody,
            "'START_NOT_THE_LEDGER', statement_day, NULL",
            "cash_genesis_counts_from_one",
        ),
    ] {
        assert_eq!(
            refused(start(generation, by, stopped)).await,
            check(constraint),
            "{generation} {by} {stopped}"
        );
    }
    assert_eq!(
        refused(start(
            "2",
            somebody,
            "'CHAIN_NOT_VERIFIED', statement_day, NULL"
        ))
        .await
        .0,
        "23514"
    );
    assert_eq!(
        refused(
            "INSERT INTO cash_statement_pin (account, currency, statement_day, revision, source, \
               document, digest, opening_balance, closing_balance, line_count, listed_at, generation) \
             SELECT account, currency, statement_day, 9, source, document || '-of-no-start', digest, \
               opening_balance, closing_balance, line_count, now(), 9 FROM cash_statement_pin"
                .to_owned()
        )
        .await
        .0,
        "23503"
    );
    assert_eq!(books.starts().await.len(), 1);

    sqlx::raw_sql(sqlx::AssertSqlSafe(start(
        "2",
        somebody,
        "'FINAL_DAY_CORRECTED', statement_day + 1, 'a document'",
    )))
    .execute(books.database.pool())
    .await
    .unwrap();
    assert_eq!(
        refused(start(
            "3",
            "(SELECT request_id FROM cash_genesis WHERE generation = 2), 'ada', 'OTHER', 'a reason', \
             'a reference'",
            "'START_NOT_THE_LEDGER', statement_day, NULL"
        ))
        .await,
        (
            "23505".to_owned(),
            Some("cash_genesis_answers_a_request_once".to_owned())
        )
    );
}
