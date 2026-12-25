mod support;

use jaypay_business_zone::BusinessZone;
use jaypay_common::business_zone::known_to;

#[tokio::test]
async fn a_zone_is_taken_when_postgresql_and_the_code_see_the_same_midnights() {
    let (_container, database) = support::postgres().await;

    for name in ["Asia/Tokyo", "Asia/Seoul", "UTC", "America/New_York"] {
        let zone = BusinessZone::named(name).unwrap();
        known_to(database.pool(), &zone).await.unwrap();
    }
}

#[tokio::test]
async fn a_name_postgresql_reads_as_an_abbreviation_without_daylight_saving_time_is_refused() {
    let (_container, database) = support::postgres().await;
    let zone = BusinessZone::named("CET").unwrap();

    let refused = known_to(database.pool(), &zone).await.unwrap_err();

    assert!(
        refused
            .to_string()
            .starts_with("PostgreSQL and the service disagree about the midnight of CET"),
        "{refused}"
    );
}
