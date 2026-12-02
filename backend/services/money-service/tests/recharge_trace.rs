mod support;

use opentelemetry::{global, trace::TracerProvider};
use opentelemetry_sdk::{propagation::TraceContextPropagator, trace::SdkTracerProvider};
use support::{Money, TEST_TIMEOUT, banking::Banking, change_body, new_request_id};
use tracing_subscriber::layer::SubscriberExt;

const TRACE_ID: &str = "4bf92f3577b34da6a3ce929d0e0e4736";

#[tokio::test(flavor = "multi_thread")]
async fn a_step_of_a_recharge_is_sent_in_the_trace_of_the_request_that_started_it() {
    let provider = SdkTracerProvider::builder().build();
    tracing::subscriber::set_global_default(
        tracing_subscriber::registry()
            .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("test"))),
    )
    .unwrap();
    global::set_text_map_propagator(TraceContextPropagator::new());
    let banking = Banking::default();
    let money = Money::start_recharging(&banking, TEST_TIMEOUT).await;
    let process = money.process().await;
    let member = money.member_with_balance(0).await;

    let answer = reqwest::Client::new()
        .post(format!("{}/money/increase-eda", money.service))
        .header("content-type", "application/json")
        .header("traceparent", format!("00-{TRACE_ID}-00f067aa0ba902b7-01"))
        .body(change_body(&new_request_id(), &member, "700"))
        .send()
        .await
        .unwrap();
    let status = answer.status();
    money.new_steps_are_due().await;
    process.steps.run_once().await.unwrap();

    assert_eq!(status, reqwest::StatusCode::OK);
    let traceparents = money.members.traceparents();
    assert_eq!(traceparents.len(), 1, "{traceparents:?}");
    assert!(
        traceparents[0].starts_with(&format!("00-{TRACE_ID}-")),
        "{traceparents:?}"
    );
}
