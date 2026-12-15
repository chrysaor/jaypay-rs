pub const LONGEST_REQUEST_ID: usize = 64;
pub const RECHARGE_PREFIX: &str = "recharge-";
pub const REFUND_SUFFIX: &str = "-refund";
pub const LONGEST_RECHARGE_REQUEST_ID: usize =
    LONGEST_REQUEST_ID - RECHARGE_PREFIX.len() - REFUND_SUFFIX.len();
