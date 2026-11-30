#[derive(Debug, PartialEq, Eq)]
pub struct MoneySumNotConfirmed;

pub fn add_up(balances: impl IntoIterator<Item = i64>) -> i64 {
    balances.into_iter().fold(0, i64::wrapping_add)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sum_past_the_largest_balance_wraps_like_a_java_long() {
        assert_eq!(add_up([i64::MAX, 1]), i64::MIN);
        assert_eq!(add_up([]), 0);
    }
}
