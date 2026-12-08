mod support;

use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU32, Ordering},
};

use jaypay_common::{
    consumer::{Handler, Refused},
    database::Database,
    parked::{Ending, ParkedRecords},
    staff::StaffReason,
};
use support::postgres;

const GROUP: &str = "test-group";
const TOPIC: &str = "test.events";

#[derive(Clone, Default)]
struct Taking {
    takes: Arc<AtomicBool>,
    later: Arc<AtomicBool>,
    handed: Arc<AtomicU32>,
}

impl Handler for Taking {
    async fn handle(&self, value: Option<&[u8]>) -> Result<(), Refused> {
        self.handed.fetch_add(1, Ordering::SeqCst);
        if self.takes.load(Ordering::SeqCst) {
            Ok(())
        } else if self.later.load(Ordering::SeqCst) {
            Err(Refused::Later)
        } else {
            Err(Refused::Never(format!(
                "still not a record: {}",
                String::from_utf8_lossy(value.unwrap_or_default())
            )))
        }
    }
}

fn staff() -> StaffReason {
    StaffReason {
        code: "OTHER",
        note: "Checked with the sender".to_owned(),
        reference: Some("TICKET-7".to_owned()),
        staff: "operator-1".to_owned(),
    }
}

async fn park(database: &Database, group: &str, offset: i64, value: &str) {
    sqlx::query(
        "INSERT INTO kafka_parked_record (consumer_group, topic, kafka_partition, kafka_offset, record_value, error, tries) \
         VALUES ($1, $2, 0, $3, $4, 'not a record', 1)",
    )
    .bind(group)
    .bind(TOPIC)
    .bind(offset)
    .bind(value.as_bytes())
    .execute(database.pool())
    .await
    .unwrap();
}

type Ended = (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    i32,
    String,
);

async fn row(database: &Database, offset: i64) -> Ended {
    sqlx::query_as(
        "SELECT ended_how, ended_by, ended_code, ended_note, ended_reference, tries, error \
         FROM kafka_parked_record WHERE consumer_group = $1 AND kafka_offset = $2",
    )
    .bind(GROUP)
    .bind(offset)
    .fetch_one(database.pool())
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn lists_the_open_records_of_its_own_group_oldest_first_with_their_number() {
    let (_postgres, database) = postgres().await;
    park(&database, GROUP, 4, "first").await;
    park(&database, GROUP, 9, "second").await;
    park(&database, "another-group", 1, "theirs").await;
    let records = ParkedRecords::new(database.clone(), GROUP);

    let list = records.open().await.unwrap();

    assert_eq!(list.count, 2);
    assert_eq!(
        list.oldest
            .iter()
            .map(|parked| (parked.offset, parked.value.clone().unwrap()))
            .collect::<Vec<_>>(),
        [(4, b"first".to_vec()), (9, b"second".to_vec())]
    );
    assert_eq!(list.oldest[0].topic, TOPIC);
    assert_eq!(list.oldest[0].error, "not a record");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_record_its_handler_takes_now_leaves_the_list_and_keeps_who_processed_it_and_why() {
    let (_postgres, database) = postgres().await;
    park(&database, GROUP, 4, "first").await;
    let records = ParkedRecords::new(database.clone(), GROUP);
    let handler = Taking::default();
    handler.takes.store(true, Ordering::SeqCst);

    let ending = records
        .process_again(&handler, TOPIC, 0, 4, &staff())
        .await
        .unwrap();

    assert_eq!(ending, Ending::Ended);
    assert_eq!(records.open().await.unwrap().count, 0);
    assert_eq!(
        row(&database, 4).await,
        (
            Some("PROCESSED".to_owned()),
            Some("operator-1".to_owned()),
            Some("OTHER".to_owned()),
            Some("Checked with the sender".to_owned()),
            Some("TICKET-7".to_owned()),
            1,
            "not a record".to_owned()
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_record_its_handler_still_refuses_stays_in_the_list_with_the_new_error_and_one_more_try()
{
    let (_postgres, database) = postgres().await;
    park(&database, GROUP, 4, "first").await;
    let records = ParkedRecords::new(database.clone(), GROUP);
    let handler = Taking::default();

    let never = records
        .process_again(&handler, TOPIC, 0, 4, &staff())
        .await
        .unwrap();
    handler.later.store(true, Ordering::SeqCst);
    let later = records
        .process_again(&handler, TOPIC, 0, 4, &staff())
        .await
        .unwrap();

    assert_eq!((never, later), (Ending::StillRefused, Ending::StillRefused));
    assert_eq!(records.open().await.unwrap().count, 1);
    let (how, by, _, _, _, tries, error) = row(&database, 4).await;
    assert_eq!((how, by, tries), (None, None, 3));
    assert_eq!(error, "The handler asked to get the record again later");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_closed_record_leaves_the_list_without_its_handler_and_is_not_processed_afterwards() {
    let (_postgres, database) = postgres().await;
    park(&database, GROUP, 4, "first").await;
    let records = ParkedRecords::new(database.clone(), GROUP);
    let handler = Taking::default();
    handler.takes.store(true, Ordering::SeqCst);

    let closed = records.close(TOPIC, 0, 4, &staff()).await.unwrap();
    let again = records
        .process_again(&handler, TOPIC, 0, 4, &staff())
        .await
        .unwrap();
    let closed_again = records.close(TOPIC, 0, 4, &staff()).await.unwrap();

    assert_eq!(
        (closed, again, closed_again),
        (Ending::Ended, Ending::NotOpen, Ending::NotOpen)
    );
    assert_eq!(handler.handed.load(Ordering::SeqCst), 0);
    assert_eq!(row(&database, 4).await.0.as_deref(), Some("CLOSED"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_record_processed_twice_is_handed_to_its_handler_once() {
    let (_postgres, database) = postgres().await;
    park(&database, GROUP, 4, "first").await;
    let records = ParkedRecords::new(database.clone(), GROUP);
    let handler = Taking::default();
    handler.takes.store(true, Ordering::SeqCst);

    let by = staff();
    let (first, second) = tokio::join!(
        records.process_again(&handler, TOPIC, 0, 4, &by),
        records.process_again(&handler, TOPIC, 0, 4, &by)
    );

    let mut endings = [first.unwrap(), second.unwrap()];
    endings.sort_by_key(|ending| *ending != Ending::Ended);
    assert_eq!(endings, [Ending::Ended, Ending::NotOpen]);
    assert_eq!(handler.handed.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_record_that_was_never_parked_or_belongs_to_another_group_is_unknown() {
    let (_postgres, database) = postgres().await;
    park(&database, "another-group", 4, "theirs").await;
    let records = ParkedRecords::new(database.clone(), GROUP);

    assert_eq!(
        records.close(TOPIC, 0, 4, &staff()).await.unwrap(),
        Ending::Unknown
    );
    assert_eq!(
        records
            .process_again(&Taking::default(), TOPIC, 0, 5, &staff())
            .await
            .unwrap(),
        Ending::Unknown
    );
}
