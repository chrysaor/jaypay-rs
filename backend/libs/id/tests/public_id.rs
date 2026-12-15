use std::collections::HashSet;

use jaypay_id::{
    InvalidPublicId, PaymentPublicId, PayoutPublicId, RefundPublicId, RemittancePublicId,
};
use uuid::{Uuid, Version};

fn text_of(prefix: &str, uuid: Uuid) -> String {
    format!("{prefix}{}", uuid.simple())
}

#[test]
fn a_generated_id_is_a_uuid_v7_written_as_its_prefix_and_32_lowercase_hex_digits() {
    let ids = [
        ("pay_", PaymentPublicId::generate().to_string()),
        ("rfd_", RefundPublicId::generate().to_string()),
        ("po_", PayoutPublicId::generate().to_string()),
        ("rem_", RemittancePublicId::generate().to_string()),
    ];

    for (prefix, text) in ids {
        let digits = text.strip_prefix(prefix).unwrap();
        assert_eq!(digits.len(), 32, "{text}");
        assert!(
            digits
                .bytes()
                .all(|digit| matches!(digit, b'0'..=b'9' | b'a'..=b'f')),
            "{text}"
        );
        assert_eq!(
            Uuid::try_parse(digits).unwrap().get_version(),
            Some(Version::SortRand),
            "{text}"
        );
    }
}

#[test]
fn two_generated_ids_differ() {
    let ids: HashSet<PaymentPublicId> = (0..1000).map(|_| PaymentPublicId::generate()).collect();

    assert_eq!(ids.len(), 1000);
}

#[test]
fn the_text_of_an_id_parses_back_to_the_same_id() {
    let payment = PaymentPublicId::generate();
    let refund = RefundPublicId::generate();
    let payout = PayoutPublicId::generate();
    let remittance = RemittancePublicId::generate();

    assert_eq!(payment.to_string().parse(), Ok(payment));
    assert_eq!(refund.to_string().parse(), Ok(refund));
    assert_eq!(payout.to_string().parse(), Ok(payout));
    assert_eq!(remittance.to_string().parse(), Ok(remittance));
}

#[test]
fn an_id_is_its_uuid_with_a_prefix() {
    let uuid = Uuid::now_v7();

    let id = PaymentPublicId::try_from(uuid).unwrap();

    assert_eq!(id.as_uuid(), uuid);
    assert_eq!(id.to_string(), text_of("pay_", uuid));
    assert_eq!(text_of("pay_", uuid).parse(), Ok(id));
}

#[test]
fn the_prefix_of_another_resource_is_refused() {
    let digits = Uuid::now_v7().simple().to_string();

    for prefix in ["rfd_", "po_", "rem_", "pay", "PAY_", ""] {
        assert_eq!(
            format!("{prefix}{digits}").parse::<PaymentPublicId>(),
            Err(InvalidPublicId::WrongPrefix),
            "{prefix}"
        );
    }
    assert_eq!(
        format!("pay_{digits}").parse::<PayoutPublicId>(),
        Err(InvalidPublicId::WrongPrefix)
    );
    assert_eq!(
        format!("pay_{digits}").parse::<RefundPublicId>(),
        Err(InvalidPublicId::WrongPrefix)
    );
    assert_eq!(
        format!("pay_{digits}").parse::<RemittancePublicId>(),
        Err(InvalidPublicId::WrongPrefix)
    );
}

#[test]
fn a_text_that_is_not_32_digits_long_is_refused() {
    let uuid = Uuid::now_v7();
    let digits = uuid.simple().to_string();

    for text in [
        "pay_".to_owned(),
        format!("pay_{}", &digits[..31]),
        format!("pay_{digits}0"),
        format!("pay_{}", uuid.hyphenated()),
        format!("pay_ {digits}"),
        format!("pay_{digits}\n"),
    ] {
        assert_eq!(
            text.parse::<PaymentPublicId>(),
            Err(InvalidPublicId::WrongLength),
            "{text}"
        );
    }
}

#[test]
fn a_digit_that_is_not_lowercase_hex_is_refused() {
    let digits = Uuid::now_v7().simple().to_string();
    let uppercase = digits.replace(|digit: char| digit.is_ascii_lowercase(), "A");
    let not_hex = format!("{}g", &digits[..31]);
    let with_sign = format!("+{}", &digits[..31]);
    let not_ascii = format!("{}é", &digits[..30]);

    for digits in [
        digits.to_ascii_uppercase(),
        uppercase,
        not_hex,
        with_sign,
        not_ascii,
    ] {
        assert_eq!(
            format!("pay_{digits}").parse::<PaymentPublicId>(),
            Err(InvalidPublicId::NotLowercaseHex),
            "{digits}"
        );
    }
}

#[test]
fn a_payment_a_refund_and_a_payout_take_a_uuid_v7_only() {
    let v4 = Uuid::new_v4();

    for uuid in [v4, Uuid::nil(), Uuid::max()] {
        assert_eq!(
            text_of("pay_", uuid).parse::<PaymentPublicId>(),
            Err(InvalidPublicId::WrongVersion)
        );
        assert_eq!(
            text_of("rfd_", uuid).parse::<RefundPublicId>(),
            Err(InvalidPublicId::WrongVersion)
        );
        assert_eq!(
            text_of("po_", uuid).parse::<PayoutPublicId>(),
            Err(InvalidPublicId::WrongVersion)
        );
        assert_eq!(
            PaymentPublicId::try_from(uuid),
            Err(InvalidPublicId::WrongVersion)
        );
        assert_eq!(
            RefundPublicId::try_from(uuid),
            Err(InvalidPublicId::WrongVersion)
        );
        assert_eq!(
            PayoutPublicId::try_from(uuid),
            Err(InvalidPublicId::WrongVersion)
        );
    }
}

#[test]
fn a_remittance_takes_a_uuid_v4_and_a_uuid_v7_and_no_other() {
    let v4 = Uuid::new_v4();
    let v7 = Uuid::now_v7();

    assert_eq!(
        text_of("rem_", v4)
            .parse::<RemittancePublicId>()
            .map(|id| id.as_uuid()),
        Ok(v4)
    );
    assert_eq!(
        RemittancePublicId::try_from(v4).map(|id| id.as_uuid()),
        Ok(v4)
    );
    assert_eq!(
        RemittancePublicId::try_from(v7).map(|id| id.as_uuid()),
        Ok(v7)
    );
    for uuid in [Uuid::nil(), Uuid::max()] {
        assert_eq!(
            text_of("rem_", uuid).parse::<RemittancePublicId>(),
            Err(InvalidPublicId::WrongVersion)
        );
        assert_eq!(
            RemittancePublicId::try_from(uuid),
            Err(InvalidPublicId::WrongVersion)
        );
    }
}

#[test]
fn a_uuid_whose_variant_is_not_the_one_of_the_rfc_is_refused() {
    let mut bytes = Uuid::now_v7().into_bytes();
    bytes[8] &= 0x3f;

    let uuid = Uuid::from_bytes(bytes);

    assert_eq!(uuid.get_version(), Some(Version::SortRand));
    assert_eq!(
        PaymentPublicId::try_from(uuid),
        Err(InvalidPublicId::WrongVersion)
    );
    assert_eq!(
        RemittancePublicId::try_from(uuid),
        Err(InvalidPublicId::WrongVersion)
    );
}

#[test]
fn json_holds_an_id_as_its_text() {
    let id = PayoutPublicId::generate();

    let json = serde_json::to_value(id).unwrap();

    assert_eq!(json, serde_json::Value::String(id.to_string()));
    assert_eq!(serde_json::from_value::<PayoutPublicId>(json).unwrap(), id);
    assert_eq!(
        serde_json::from_str::<PayoutPublicId>(&format!("\"{id}\"")).unwrap(),
        id
    );
}

#[test]
fn json_that_is_not_the_text_of_the_id_is_refused() {
    let uuid = Uuid::now_v7();

    for json in [
        serde_json::json!(text_of("pay_", uuid)),
        serde_json::json!(uuid.to_string()),
        serde_json::json!(uuid.simple().to_string()),
        serde_json::json!(text_of("po_", Uuid::new_v4())),
        serde_json::json!(17),
        serde_json::json!(null),
    ] {
        assert!(
            serde_json::from_value::<PayoutPublicId>(json.clone()).is_err(),
            "{json}"
        );
    }
}

#[test]
fn a_refusal_says_what_is_wrong() {
    assert_eq!(
        "po_1".parse::<PayoutPublicId>().unwrap_err().to_string(),
        "a public id has 32 digits after its prefix"
    );
    assert_eq!(
        serde_json::from_value::<PayoutPublicId>(serde_json::json!("pay_1"))
            .unwrap_err()
            .to_string(),
        "a public id starts with the prefix of its resource"
    );
}
