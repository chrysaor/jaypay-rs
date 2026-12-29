use super::PaymentService;

impl<S, M, W, B, F, H, E> PaymentService<S, M, W, B, F, H, E> {
    pub fn pays_by_batch(&self) -> bool {
        self.payouts.in_batches
    }
}
