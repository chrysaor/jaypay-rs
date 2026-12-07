use time::OffsetDateTime;

pub const ID_MAX: usize = 255;
pub const REASON_MAX: usize = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FlowType {
    Recharge,
    Remittance,
    Payment,
    Settlement,
    Refund,
}

impl FlowType {
    pub const ALL: [Self; 5] = [
        Self::Recharge,
        Self::Remittance,
        Self::Payment,
        Self::Settlement,
        Self::Refund,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Recharge => "RECHARGE",
            Self::Remittance => "REMITTANCE",
            Self::Payment => "PAYMENT",
            Self::Settlement => "SETTLEMENT",
            Self::Refund => "REFUND",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == text)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FlowStep {
    RechargeRequested,
    MembershipChecked,
    BankAccountChecked,
    BankCharged,
    WalletIncreased,
    RechargeFailed,
    ChargeRolledBack,
    RemittanceRequested,
    SenderDebited,
    ReceiverCredited,
    BankTransferred,
    SenderRefunded,
    PaymentRequested,
    PayerDebited,
    SettlementStarted,
    MerchantPaidOut,
    PaymentSettled,
    RefundRequested,
    PayerRefunded,
}

struct StepFacts {
    step: FlowStep,
    name: &'static str,
    flow_type: FlowType,
    completes_flow: bool,
}

const fn facts(
    step: FlowStep,
    name: &'static str,
    flow_type: FlowType,
    completes_flow: bool,
) -> StepFacts {
    StepFacts {
        step,
        name,
        flow_type,
        completes_flow,
    }
}

const STEPS: [StepFacts; 19] = [
    facts(
        FlowStep::RechargeRequested,
        "RECHARGE_REQUESTED",
        FlowType::Recharge,
        false,
    ),
    facts(
        FlowStep::MembershipChecked,
        "MEMBERSHIP_CHECKED",
        FlowType::Recharge,
        false,
    ),
    facts(
        FlowStep::BankAccountChecked,
        "BANK_ACCOUNT_CHECKED",
        FlowType::Recharge,
        false,
    ),
    facts(
        FlowStep::BankCharged,
        "BANK_CHARGED",
        FlowType::Recharge,
        false,
    ),
    facts(
        FlowStep::WalletIncreased,
        "WALLET_INCREASED",
        FlowType::Recharge,
        true,
    ),
    facts(
        FlowStep::RechargeFailed,
        "RECHARGE_FAILED",
        FlowType::Recharge,
        false,
    ),
    facts(
        FlowStep::ChargeRolledBack,
        "CHARGE_ROLLED_BACK",
        FlowType::Recharge,
        false,
    ),
    facts(
        FlowStep::RemittanceRequested,
        "REMITTANCE_REQUESTED",
        FlowType::Remittance,
        false,
    ),
    facts(
        FlowStep::SenderDebited,
        "SENDER_DEBITED",
        FlowType::Remittance,
        false,
    ),
    facts(
        FlowStep::ReceiverCredited,
        "RECEIVER_CREDITED",
        FlowType::Remittance,
        true,
    ),
    facts(
        FlowStep::BankTransferred,
        "BANK_TRANSFERRED",
        FlowType::Remittance,
        true,
    ),
    facts(
        FlowStep::SenderRefunded,
        "SENDER_REFUNDED",
        FlowType::Remittance,
        false,
    ),
    facts(
        FlowStep::PaymentRequested,
        "PAYMENT_REQUESTED",
        FlowType::Payment,
        false,
    ),
    facts(
        FlowStep::PayerDebited,
        "PAYER_DEBITED",
        FlowType::Payment,
        true,
    ),
    facts(
        FlowStep::SettlementStarted,
        "SETTLEMENT_STARTED",
        FlowType::Settlement,
        false,
    ),
    facts(
        FlowStep::MerchantPaidOut,
        "MERCHANT_PAID_OUT",
        FlowType::Settlement,
        false,
    ),
    facts(
        FlowStep::PaymentSettled,
        "PAYMENT_SETTLED",
        FlowType::Settlement,
        true,
    ),
    facts(
        FlowStep::RefundRequested,
        "REFUND_REQUESTED",
        FlowType::Refund,
        false,
    ),
    facts(
        FlowStep::PayerRefunded,
        "PAYER_REFUNDED",
        FlowType::Refund,
        true,
    ),
];

impl FlowStep {
    fn facts(self) -> &'static StepFacts {
        &STEPS[self as usize]
    }

    pub fn as_str(self) -> &'static str {
        self.facts().name
    }

    pub fn parse(text: &str) -> Option<Self> {
        STEPS
            .iter()
            .find(|facts| facts.name == text)
            .map(|facts| facts.step)
    }

    pub fn flow_type(self) -> FlowType {
        self.facts().flow_type
    }

    pub fn completes_flow(self) -> bool {
        self.facts().completes_flow
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    InProgress,
    Succeeded,
    Failed,
}

impl Outcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InProgress => "IN_PROGRESS",
            Self::Succeeded => "SUCCEEDED",
            Self::Failed => "FAILED",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [Self::InProgress, Self::Succeeded, Self::Failed]
            .into_iter()
            .find(|outcome| outcome.as_str() == text)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlowStatus {
    InProgress,
    Succeeded,
    Failed,
}

impl FlowStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InProgress => "IN_PROGRESS",
            Self::Succeeded => "SUCCEEDED",
            Self::Failed => "FAILED",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [Self::InProgress, Self::Succeeded, Self::Failed]
            .into_iter()
            .find(|status| status.as_str() == text)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FlowRef {
    flow_type: FlowType,
    flow_id: String,
}

impl FlowRef {
    pub fn new(flow_type: FlowType, flow_id: &str) -> Option<Self> {
        let flow = Self {
            flow_type,
            flow_id: flow_id.to_owned(),
        };
        (present(flow_id) && flow.key().chars().count() <= ID_MAX).then_some(flow)
    }

    pub fn flow_type(&self) -> FlowType {
        self.flow_type
    }

    pub fn flow_id(&self) -> &str {
        &self.flow_id
    }

    pub fn key(&self) -> String {
        format!("{}/{}", self.flow_type.as_str(), self.flow_id)
    }
}

fn present(value: &str) -> bool {
    !value.trim().is_empty() && value.chars().count() <= ID_MAX
}

fn at_most(value: Option<&str>, max: usize) -> bool {
    value.is_none_or(|value| value.chars().count() <= max)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordedStep {
    pub step: FlowStep,
    pub service: String,
    pub outcome: Outcome,
    pub reason: Option<String>,
    pub occurred_at: OffsetDateTime,
    pub membership_id: Option<String>,
    pub amount: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReportedStep {
    flow: FlowRef,
    step: RecordedStep,
}

impl ReportedStep {
    pub fn new(flow: FlowRef, step: RecordedStep) -> Option<Self> {
        (step.step.flow_type() == flow.flow_type
            && present(&step.service)
            && at_most(step.reason.as_deref(), REASON_MAX)
            && at_most(step.membership_id.as_deref(), ID_MAX))
        .then_some(Self { flow, step })
    }

    pub fn flow(&self) -> &FlowRef {
        &self.flow
    }

    pub fn step(&self) -> &RecordedStep {
        &self.step
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlowSummary {
    pub flow: FlowRef,
    pub status: FlowStatus,
    pub membership_id: Option<String>,
    pub amount: Option<i64>,
    pub started_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
    pub last_step: FlowStep,
    pub failed_step: Option<FlowStep>,
    pub step_count: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Flow {
    pub summary: FlowSummary,
    pub steps: Vec<RecordedStep>,
}

impl Flow {
    pub fn of(flow: FlowRef, mut steps: Vec<RecordedStep>) -> Option<Self> {
        steps.sort_by_key(|recorded| recorded.step);
        let last_step = steps.last()?.step;
        let failed_step = steps
            .iter()
            .find(|recorded| recorded.outcome == Outcome::Failed)
            .map(|recorded| recorded.step);
        let completed = steps.iter().any(|recorded| {
            recorded.step.completes_flow() && recorded.outcome == Outcome::Succeeded
        });
        let status = match (failed_step, completed) {
            (Some(_), _) => FlowStatus::Failed,
            (None, true) => FlowStatus::Succeeded,
            (None, false) => FlowStatus::InProgress,
        };
        let times = steps.iter().map(|recorded| recorded.occurred_at);
        let summary = FlowSummary {
            flow,
            status,
            membership_id: steps
                .iter()
                .find_map(|recorded| recorded.membership_id.clone()),
            amount: steps.iter().find_map(|recorded| recorded.amount),
            started_at: times.clone().min()?,
            updated_at: times.max()?,
            last_step,
            failed_step,
            step_count: i32::try_from(steps.len()).unwrap_or(i32::MAX),
        };
        Some(Self { summary, steps })
    }
}

#[cfg(test)]
mod tests {

    use super::*;
    use time::Duration;
    use time::format_description::well_known::Rfc3339;

    fn start() -> OffsetDateTime {
        OffsetDateTime::parse("2026-11-26T01:00:00Z", &Rfc3339).unwrap()
    }

    fn step(step: FlowStep, outcome: Outcome, millis: i64) -> RecordedStep {
        RecordedStep {
            step,
            service: "money-service".into(),
            outcome,
            reason: (outcome == Outcome::Failed).then(|| "why".into()),
            occurred_at: start() + Duration::milliseconds(millis),
            membership_id: Some("12".into()),
            amount: Some(700),
        }
    }

    fn flow(flow_type: FlowType, steps: Vec<RecordedStep>) -> Flow {
        Flow::of(FlowRef::new(flow_type, "f-1").unwrap(), steps).unwrap()
    }

    fn order(flow: &Flow) -> Vec<FlowStep> {
        flow.steps.iter().map(|recorded| recorded.step).collect()
    }

    use FlowStep::*;
    use Outcome::*;

    #[test]
    fn a_flow_whose_wallet_was_increased_succeeded() {
        let flow = flow(
            FlowType::Recharge,
            vec![
                step(RechargeRequested, Succeeded, 0),
                step(MembershipChecked, Succeeded, 10),
                step(BankAccountChecked, Succeeded, 20),
                step(BankCharged, Succeeded, 30),
                step(WalletIncreased, Succeeded, 40),
            ],
        );

        assert_eq!(flow.summary.status, FlowStatus::Succeeded);
        assert_eq!(flow.summary.last_step, WalletIncreased);
        assert_eq!(flow.summary.failed_step, None);
        assert_eq!(flow.summary.step_count, 5);
        assert_eq!(flow.summary.started_at, start());
        assert_eq!(
            flow.summary.updated_at,
            start() + Duration::milliseconds(40)
        );
    }

    #[test]
    fn a_flow_that_has_not_reached_its_last_step_is_in_progress_even_when_a_step_waits_on_the_bank()
    {
        let flow = flow(
            FlowType::Recharge,
            vec![
                step(RechargeRequested, Succeeded, 0),
                step(BankCharged, InProgress, 30),
            ],
        );

        assert_eq!(flow.summary.status, FlowStatus::InProgress);
        assert_eq!(flow.summary.last_step, BankCharged);
    }

    #[test]
    fn a_flow_fails_at_its_first_failed_step_and_stays_failed_after_its_rollback() {
        let flow = flow(
            FlowType::Recharge,
            vec![
                step(ChargeRolledBack, Succeeded, 60),
                step(RechargeRequested, Succeeded, 0),
                step(RechargeFailed, Failed, 50),
                step(MembershipChecked, Failed, 10),
            ],
        );

        assert_eq!(flow.summary.status, FlowStatus::Failed);
        assert_eq!(flow.summary.failed_step, Some(MembershipChecked));
        assert_eq!(flow.summary.last_step, ChargeRolledBack);
    }

    #[test]
    fn orders_the_steps_of_a_remittance_by_its_flow_when_the_clock_steps_back_between_them() {
        let flow = flow(
            FlowType::Remittance,
            vec![
                step(SenderDebited, Succeeded, 0),
                step(ReceiverCredited, Succeeded, 40),
                step(RemittanceRequested, Succeeded, 80),
            ],
        );

        assert_eq!(
            order(&flow),
            [RemittanceRequested, SenderDebited, ReceiverCredited]
        );
        assert_eq!(flow.summary.status, FlowStatus::Succeeded);
        assert_eq!(flow.summary.last_step, ReceiverCredited);
        assert_eq!(flow.summary.started_at, start());
        assert_eq!(
            flow.summary.updated_at,
            start() + Duration::milliseconds(80)
        );
    }

    #[test]
    fn fails_at_the_first_failed_step_of_the_flow_when_a_later_step_carries_an_earlier_time() {
        let flow = flow(
            FlowType::Recharge,
            vec![
                step(RechargeRequested, Succeeded, 50),
                step(MembershipChecked, Succeeded, 60),
                step(BankAccountChecked, Succeeded, 70),
                step(BankCharged, Failed, 90),
                step(RechargeFailed, Failed, 20),
            ],
        );

        assert_eq!(flow.summary.status, FlowStatus::Failed);
        assert_eq!(flow.summary.failed_step, Some(BankCharged));
        assert_eq!(flow.summary.last_step, RechargeFailed);
        assert_eq!(
            flow.summary.started_at,
            start() + Duration::milliseconds(20)
        );
        assert_eq!(
            flow.summary.updated_at,
            start() + Duration::milliseconds(90)
        );
    }

    #[test]
    fn keeps_each_flow_in_the_order_its_services_report_the_steps_while_every_clock_runs_backwards()
    {
        for (flow_type, reported) in [
            (
                FlowType::Recharge,
                vec![
                    RechargeRequested,
                    MembershipChecked,
                    BankAccountChecked,
                    BankCharged,
                    WalletIncreased,
                ],
            ),
            (
                FlowType::Recharge,
                vec![RechargeRequested, MembershipChecked, RechargeFailed],
            ),
            (
                FlowType::Recharge,
                vec![
                    RechargeRequested,
                    MembershipChecked,
                    BankAccountChecked,
                    BankCharged,
                    RechargeFailed,
                    ChargeRolledBack,
                ],
            ),
            (
                FlowType::Remittance,
                vec![
                    RemittanceRequested,
                    SenderDebited,
                    ReceiverCredited,
                    SenderRefunded,
                ],
            ),
            (
                FlowType::Remittance,
                vec![
                    RemittanceRequested,
                    SenderDebited,
                    BankTransferred,
                    SenderRefunded,
                ],
            ),
            (FlowType::Payment, vec![PaymentRequested, PayerDebited]),
            (
                FlowType::Settlement,
                vec![SettlementStarted, MerchantPaidOut, PaymentSettled],
            ),
            (FlowType::Refund, vec![RefundRequested, PayerRefunded]),
        ] {
            let count = i64::try_from(reported.len()).unwrap();
            let mut recorded: Vec<RecordedStep> = reported
                .iter()
                .zip(0..)
                .map(|(reported, index)| step(*reported, Succeeded, 10 * (count - index)))
                .collect();
            recorded.reverse();

            let flow = flow(flow_type, recorded);

            assert_eq!(order(&flow), reported);
            assert_eq!(flow.summary.last_step, *reported.last().unwrap());
        }
    }

    #[test]
    fn takes_the_member_and_the_amount_from_whichever_step_carries_them() {
        let flow = flow(
            FlowType::Recharge,
            vec![
                RecordedStep {
                    membership_id: None,
                    amount: None,
                    ..step(RechargeRequested, Succeeded, 0)
                },
                RecordedStep {
                    amount: None,
                    ..step(MembershipChecked, Succeeded, 1)
                },
                RecordedStep {
                    amount: Some(3000),
                    ..step(BankCharged, Succeeded, 5)
                },
            ],
        );

        assert_eq!(flow.summary.membership_id.as_deref(), Some("12"));
        assert_eq!(flow.summary.amount, Some(3000));
    }

    #[test]
    fn a_flow_without_steps_is_no_flow() {
        assert_eq!(
            Flow::of(FlowRef::new(FlowType::Payment, "p").unwrap(), Vec::new()),
            None
        );
    }

    #[test]
    fn names_every_step_and_type_the_way_the_java_enums_do() {
        for facts in &STEPS {
            assert_eq!(FlowStep::parse(facts.name), Some(facts.step));
            assert_eq!(facts.step.as_str(), facts.name);
        }
        assert_eq!(FlowStep::parse("NO_SUCH_STEP"), None);
        assert_eq!(FlowType::parse("payment"), None);
        assert_eq!(Outcome::parse("LOST"), None);
    }

    #[test]
    fn a_flow_id_is_present_and_its_key_fits_the_column() {
        let longest = "f".repeat(ID_MAX - "SETTLEMENT/".len());

        assert!(FlowRef::new(FlowType::Settlement, &longest).is_some());
        assert!(FlowRef::new(FlowType::Settlement, &format!("{longest}f")).is_none());
        assert!(FlowRef::new(FlowType::Payment, &format!("{longest}fff")).is_some());
        assert!(FlowRef::new(FlowType::Payment, " ").is_none());
        assert!(FlowRef::new(FlowType::Payment, "").is_none());
    }

    #[test]
    fn a_reported_step_belongs_to_its_flow_and_fits_the_columns() {
        let payment = FlowRef::new(FlowType::Payment, "p-1").unwrap();
        let fits = step(PaymentRequested, Failed, 0);

        assert!(ReportedStep::new(payment.clone(), fits.clone()).is_some());
        assert!(ReportedStep::new(payment.clone(), step(SenderDebited, Succeeded, 0)).is_none());
        for not_fitting in [
            RecordedStep {
                service: " ".into(),
                ..fits.clone()
            },
            RecordedStep {
                service: "s".repeat(ID_MAX + 1),
                ..fits.clone()
            },
            RecordedStep {
                reason: Some("r".repeat(REASON_MAX + 1)),
                ..fits.clone()
            },
            RecordedStep {
                membership_id: Some("7".repeat(ID_MAX + 1)),
                ..fits.clone()
            },
        ] {
            assert!(ReportedStep::new(payment.clone(), not_fitting).is_none());
        }
        assert!(
            ReportedStep::new(
                payment,
                RecordedStep {
                    reason: Some("€".repeat(REASON_MAX)),
                    ..fits
                }
            )
            .is_some()
        );
    }
}
