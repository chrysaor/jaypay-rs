use std::io::Write;
use std::process::{Command, Stdio};

fn search(input: &str) -> String {
    let mut child = Command::new(env!("CARGO_BIN_EXE_jaypay-knowledge-baseline"))
        .env_clear()
        .arg("manual")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn a_screen_message_finds_the_customer_steps_in_the_requested_language() {
    let message = "Link a bank account first. The money comes from it.";
    assert!(include_str!("../../../../frontend/apps/web/src/screens/Wallet.tsx").contains(message));
    for language in ["en", "ja", "ko"] {
        let result = search(&format!("customer {language} {message}"));
        assert!(result.contains("customer-top-up |"));
        assert!(result.contains(&format!("customer.{language}.md")));
        assert!(result.contains("Add money"));
    }
}

#[test]
fn the_messages_for_a_member_without_a_bank_account_are_the_ones_the_screens_show() {
    let shown = [
        (
            include_str!("../../../../frontend/apps/web/src/MemberLayout.tsx"),
            "Link a bank account to start. You can add, send, receive and pay money once it is linked.",
        ),
        (
            include_str!("../../../../frontend/apps/web/src/screens/Send.tsx"),
            "Link a bank account first. You can send money once it is linked.",
        ),
        (
            include_str!("../../../../frontend/apps/web/src/screens/Send.tsx"),
            "can receive money. A member receives money once it has linked a bank account.",
        ),
        (
            include_str!("../../../../frontend/apps/web/src/screens/Pay.tsx"),
            "Link a bank account first. You can pay once it is linked.",
        ),
        (
            include_str!("../../../../frontend/apps/web/src/screens/Checkout.tsx"),
            "Link a bank account first. You can pay once it is linked.",
        ),
    ];
    for (screen, message) in shown {
        assert!(screen.contains(message), "{message}");
        for manual in [
            include_str!("../../../docs/manual/customer.en.md"),
            include_str!("../../../docs/manual/customer.ja.md"),
            include_str!("../../../docs/manual/customer.ko.md"),
        ] {
            assert!(manual.contains(message), "{message}");
        }
    }
}

#[test]
fn an_invalid_or_unmatched_scope_never_falls_back_to_another_chapter() {
    let input = "customer ko operator-wallet-unknown\noperator xx UNKNOWN\n../operator en UNKNOWN\ncustomer ko\nmerchant en NOT_ORDER_ID_REUSED\n";
    assert_eq!(search(input), "No exact match\n".repeat(5));
}

#[test]
fn codes_and_local_words_reach_only_the_selected_chapter() {
    for index in [
        include_str!("../../../docs/manual/index.en.md"),
        include_str!("../../../docs/manual/index.ja.md"),
        include_str!("../../../docs/manual/index.ko.md"),
    ] {
        let queries = index
            .split_once("```text\n")
            .unwrap()
            .1
            .split_once("```")
            .unwrap()
            .0;
        let expected = [
            "customer-top-up |",
            "customer-top-up |",
            "customer-refund-window |",
            "customer-refund-arrival |",
            "merchant-checkout-retry |",
            "operator-wallet-conflict |",
        ];
        assert_eq!(queries.lines().count(), expected.len());
        for (query, answer) in queries.lines().zip(expected) {
            assert!(search(query).contains(answer), "{query}");
        }
    }
}

#[test]
fn a_retry_button_is_not_proof_that_the_original_checkout_cannot_be_paid() {
    let screen = include_str!("../../../../frontend/apps/shop/src/screens/Return.tsx");
    assert!(screen.contains("The order is not paid"));
    assert!(screen.contains("Pay again"));
    for role in ["customer", "merchant"] {
        for language in ["en", "ja", "ko"] {
            let result = search(&format!("{role} {language} The order is not paid"));
            for marker in ["Pay again", "PENDING", "OPEN", "FAILED", "EXPIRED"] {
                assert!(result.contains(marker), "{role} {language} {marker}");
            }
        }
    }
}

#[test]
fn customer_refund_window_tracks_the_configured_merchant_request_period() {
    for settings in [
        include_str!("../../../../deploy/envs/local/service/payment-service.yaml"),
        include_str!("../../../../deploy/envs/dev/service/payment-service.yaml"),
        include_str!("../../../../deploy/envs/prod/service/payment-service.yaml"),
    ] {
        assert!(
            settings
                .lines()
                .any(|line| line.trim() == "PAYMENT_REFUND_WINDOW_DAYS: \"180\"")
        );
    }
    for language in ["en", "ja", "ko"] {
        let result = search(&format!("customer {language} customer-refund-window"));
        assert!(result.contains("REFUND_WINDOW_EXPIRED"));
        assert!(result.split(" [JayPay]").next().unwrap().contains("180"));
    }
}
