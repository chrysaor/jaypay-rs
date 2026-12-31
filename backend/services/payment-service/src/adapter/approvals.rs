use jaypay_common::approval_book::{ApprovalRequest, CarriedOut, CarryOut};

const NOT_IN_REVIEW: &str = "NOT_IN_REVIEW";

pub struct NoPayoutIsInReview;

impl CarryOut for NoPayoutIsInReview {
    async fn carry_out(&self, _: &ApprovalRequest) -> CarriedOut {
        CarriedOut::Overtaken(NOT_IN_REVIEW.to_owned())
    }

    async fn still_fits(&self, _: &ApprovalRequest) -> Option<bool> {
        Some(false)
    }
}
