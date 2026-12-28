mod support;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Membership, assert_default_error, assert_refused, id};

#[tokio::test]
async fn a_member_is_answered_with_the_email_opened_and_only_to_that_member_on_the_customer_site() {
    let service = Membership::start().await;
    let member = id(&service
        .sign_up("Kim", "kim@example.com", "Seoul", true)
        .await);
    let expected = json!({
        "membershipId": member.to_string(),
        "name": "Kim",
        "email": "kim@example.com",
        "address": "Seoul",
        "valid": false,
        "corp": true,
    });

    assert_eq!(
        service.get(&format!("/memberships/{member}")).await,
        (StatusCode::OK, expected.clone())
    );
    assert_eq!(
        service.get(&format!("/memberships/+{member}")).await.0,
        StatusCode::OK
    );
    assert_eq!(
        service
            .get_as(&format!("/memberships/{member}"), &member.to_string())
            .await,
        (StatusCode::OK, expected)
    );
    let (status, answer) = service
        .get_as(&format!("/memberships/{member}"), "999")
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_refused(
        &answer,
        "NOT_YOUR_MEMBERSHIP",
        "You are signed in as another member.",
    );
}

#[tokio::test]
async fn an_id_that_names_no_member_is_a_404_that_says_so() {
    let service = Membership::start().await;

    for (id, named) in [
        ("1", "1"),
        ("x", "x"),
        ("99999999999999999999", "99999999999999999999"),
        ("%20", " "),
    ] {
        let (status, answer) = service.get(&format!("/memberships/{id}")).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{id}");
        assert_refused(
            &answer,
            "MEMBERSHIP_NOT_FOUND",
            &format!("No membership has the id {named}."),
        );
    }
}

#[tokio::test]
async fn an_email_the_vault_key_does_not_open_is_a_500() {
    let service = Membership::start().await;
    service.insert(7, Some("Kim"), "Seoul", true, false).await;
    sqlx::query("UPDATE membership SET email = 'upgrade@example.invalid'")
        .execute(service.database.pool())
        .await
        .unwrap();

    let (status, answer) = service.get("/memberships/7").await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_default_error(&answer, 500, "Internal Server Error", "/memberships/7");
    let (status, _) = service.get("/memberships/address/Seoul").await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    let (status, answer) = service.get("/memberships/7/name").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        answer,
        json!({ "membershipId": "7", "name": "Kim", "corp": false })
    );
}

#[tokio::test]
async fn the_public_name_and_the_merchants_show_valid_members_only_and_no_email() {
    let service = Membership::start().await;
    service.insert(1, Some("Beta"), "Seoul", true, true).await;
    service.insert(2, Some("Alpha"), "Seoul", true, true).await;
    service.insert(3, Some("Alpha"), "Seoul", true, true).await;
    service.insert(4, Some("Gone"), "Seoul", false, true).await;
    service
        .insert(5, Some("Person"), "Seoul", true, false)
        .await;

    assert_eq!(
        service.get("/memberships/merchants").await,
        (
            StatusCode::OK,
            json!({
                "merchants": [
                    { "membershipId": "3", "name": "Alpha", "corp": true },
                    { "membershipId": "2", "name": "Alpha", "corp": true },
                    { "membershipId": "1", "name": "Beta", "corp": true },
                ],
                "nextBefore": null,
            })
        )
    );
    assert_eq!(
        service.get_as("/memberships/5/name", "1").await,
        (
            StatusCode::OK,
            json!({ "membershipId": "5", "name": "Person", "corp": false })
        )
    );
    for missing in ["4", "6", "x"] {
        let (status, answer) = service.get(&format!("/memberships/{missing}/name")).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{missing}");
        assert_refused(
            &answer,
            "MEMBERSHIP_NOT_FOUND",
            &format!("No membership has the id {missing}."),
        );
    }
}

#[tokio::test]
async fn members_at_an_address_are_answered_with_their_emails_opened() {
    let service = Membership::start().await;
    service
        .sign_up("Kim", "kim@example.com", "Seo cho/1", false)
        .await;
    service
        .sign_up("Lee", "lee@example.com", "Busan", false)
        .await;

    let (status, answer) = service.get("/memberships/address/Seo%20cho%2F1").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(answer.as_array().unwrap().len(), 1, "{answer}");
    assert_eq!(answer[0]["email"], "kim@example.com");
    assert_eq!(
        service.get("/memberships/address/Jeju").await,
        (StatusCode::OK, json!([]))
    );
}

fn names(answer: &Value) -> Vec<&str> {
    answer["members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|member| member["name"].as_str().unwrap_or("-"))
        .collect()
}

#[tokio::test]
async fn the_member_list_pages_newest_first_and_searches_a_name_or_an_id() {
    let service = Membership::start().await;
    for (id, name) in [
        (1, "Kim Jay"),
        (2, "kim_su"),
        (3, "Lee 100%"),
        (4, "PARK!"),
        (5, "kimchi"),
    ] {
        service
            .insert(id, Some(name), "Seoul", id != 2, id == 4)
            .await;
    }
    service.insert(6, None, "Seoul", true, false).await;

    let (status, answer) = service.get("/memberships").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(answer["page"], 0);
    assert_eq!(answer["size"], 20);
    assert_eq!(answer["total"], 6);
    assert_eq!(
        answer["members"][0],
        json!({ "membershipId": "6", "name": null, "corp": false, "valid": true })
    );
    assert_eq!(
        answer["members"][2],
        json!({ "membershipId": "4", "name": "PARK!", "corp": true, "valid": true })
    );

    let (_, answer) = service.get("/memberships?search=%20KIM%20&size=2").await;
    assert_eq!(
        (names(&answer), answer["total"].clone()),
        (vec!["kimchi", "kim_su"], json!(3))
    );
    let (_, answer) = service.get("/memberships?search=kim&size=2&page=1").await;
    assert_eq!(names(&answer), ["Kim Jay"]);
    let (_, answer) = service.get("/memberships?search=_").await;
    assert_eq!(names(&answer), ["kim_su"]);
    let (_, answer) = service.get("/memberships?search=%25").await;
    assert_eq!(names(&answer), ["Lee 100%"]);
    let (_, answer) = service.get("/memberships?search=k!").await;
    assert_eq!(names(&answer), ["PARK!"]);

    let (_, answer) = service.get("/memberships?search=3").await;
    assert_eq!(
        (names(&answer), answer["total"].clone()),
        (vec!["Lee 100%"], json!(1))
    );
    let (_, answer) = service.get("/memberships?search=3&page=1").await;
    assert_eq!(
        (names(&answer), answer["total"].clone()),
        (Vec::<&str>::new(), json!(1))
    );
    let (_, answer) = service
        .get("/memberships?search=99999999999999999999")
        .await;
    assert_eq!(answer["total"], 0);

    let (_, answer) = service.get("/memberships?page=-4&size=0").await;
    assert_eq!(
        (
            answer["page"].clone(),
            answer["size"].clone(),
            names(&answer)
        ),
        (json!(0), json!(1), vec!["-"])
    );
    let (_, answer) = service.get("/memberships?size=1000&page=").await;
    assert_eq!(
        (answer["page"].clone(), answer["size"].clone()),
        (json!(0), json!(100))
    );
}

#[tokio::test]
async fn the_member_list_is_not_for_the_customer_site_and_takes_numbers_only() {
    let service = Membership::start().await;

    let (status, answer) = service.get_as("/memberships", "1").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_refused(
        &answer,
        "NOT_YOUR_MEMBERSHIP",
        "You are signed in as another member.",
    );

    let (status, answer) = service.get("/memberships?page=one").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_default_error(&answer, 400, "Bad Request", "/memberships");
}

#[tokio::test]
async fn a_path_the_service_does_not_serve_gets_the_default_error() {
    let service = Membership::start().await;

    let (status, answer) = service.post_json("/memberships/login", "{}").await;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
    assert_default_error(&answer, 405, "Method Not Allowed", "/memberships/login");
    let (status, answer) = service.get("/memberships/1/name/x").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_default_error(&answer, 404, "Not Found", "/memberships/1/name/x");
}

#[tokio::test]
async fn the_merchants_page_newest_first_and_are_found_by_a_part_of_their_name_or_by_their_ids() {
    let service = Membership::start().await;
    service.insert(1, Some("Beta"), "Seoul", true, true).await;
    service.insert(2, Some("Alpha"), "Seoul", true, true).await;
    service
        .insert(3, Some("alpha shop"), "Seoul", true, true)
        .await;
    service
        .insert(4, Some("Gone Alpha"), "Seoul", false, true)
        .await;
    service
        .insert(5, Some("Alpha Person"), "Seoul", true, false)
        .await;
    let merchant = |id: &str, name: &str| json!({ "membershipId": id, "name": name, "corp": true });

    assert_eq!(
        service.get("/memberships/merchants?size=2").await,
        (
            StatusCode::OK,
            json!({ "merchants": [merchant("3", "alpha shop"), merchant("2", "Alpha")], "nextBefore": 2 })
        )
    );
    assert_eq!(
        service.get("/memberships/merchants?size=2&before=2").await,
        (
            StatusCode::OK,
            json!({ "merchants": [merchant("1", "Beta")], "nextBefore": null })
        )
    );
    assert_eq!(
        service.get("/memberships/merchants?name=%20ALPHA%20").await,
        (
            StatusCode::OK,
            json!({ "merchants": [merchant("3", "alpha shop"), merchant("2", "Alpha")], "nextBefore": null })
        )
    );
    assert_eq!(
        service.get("/memberships/merchants?name=100%25").await,
        (
            StatusCode::OK,
            json!({ "merchants": [], "nextBefore": null })
        )
    );
    assert_eq!(
        service.get("/memberships/merchants?ids=1,3,4,5,9").await,
        (
            StatusCode::OK,
            json!({ "merchants": [merchant("3", "alpha shop"), merchant("1", "Beta")], "nextBefore": null })
        )
    );
    let too_many = (1..=201)
        .map(|id| id.to_string())
        .collect::<Vec<_>>()
        .join(",");
    for refused in [
        "size=0".to_owned(),
        "before=0".to_owned(),
        "ids=1,x".to_owned(),
        "ids=".to_owned(),
        format!("ids={too_many}"),
        "ids=1&name=Alpha".to_owned(),
        "ids=1&size=2".to_owned(),
    ] {
        let (status, _) = service
            .get(&format!("/memberships/merchants?{refused}"))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    }
}

#[tokio::test]
async fn a_request_without_a_page_gets_the_newest_fifty_merchants_and_the_mark_of_the_next_page() {
    let service = Membership::start().await;
    for id in 1..=51 {
        service.insert(id, Some("Shop"), "Seoul", true, true).await;
    }

    let (status, first) = service.get("/memberships/merchants").await;
    assert_eq!(status, StatusCode::OK, "{first}");
    let (_, second) = service
        .get(&format!(
            "/memberships/merchants?before={}",
            first["nextBefore"]
        ))
        .await;

    assert_eq!(first["merchants"].as_array().unwrap().len(), 50);
    assert_eq!(first["merchants"][0]["membershipId"], "51");
    assert_eq!(first["nextBefore"], 2);
    assert_eq!(
        second,
        json!({ "merchants": [{ "membershipId": "1", "name": "Shop", "corp": true }], "nextBefore": null })
    );
}
