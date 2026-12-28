use std::time::Duration;

pub const TOP_UP: i64 = 50_000;
pub const SENT: i64 = 3_000;
pub const PRICE: i64 = 4_500;
const ROUND: u64 = 6;

const BUSINESS_NUMBER_WEIGHTS: [u64; 9] = [1, 3, 7, 1, 3, 7, 1, 3, 5];
const MEMBERS_WITH_A_FREE_BUSINESS_NUMBER: u64 = 1_000_000;

pub fn business_number_of(member: u64) -> Option<String> {
    if member == 0 || member >= MEMBERS_WITH_A_FREE_BUSINESS_NUMBER {
        return None;
    }
    let first_nine = format!("{member:09}");
    let digits: Vec<u64> = first_nine
        .bytes()
        .map(|digit| u64::from(digit - b'0'))
        .collect();
    let weighted: u64 = digits
        .iter()
        .zip(BUSINESS_NUMBER_WEIGHTS)
        .map(|(digit, weight)| digit * weight)
        .sum();
    let check = (10 - (weighted + digits[8] * 5 / 10) % 10) % 10;
    Some(format!("{first_nine}{check}"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Customer {
    First,
    Second,
}

impl Customer {
    pub fn other(self) -> Self {
        match self {
            Self::First => Self::Second,
            Self::Second => Self::First,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Balances {
    pub first: i64,
    pub second: i64,
}

impl Balances {
    pub fn of(self, customer: Customer) -> i64 {
        match customer {
            Customer::First => self.first,
            Customer::Second => self.second,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    TopUp { customer: Customer, amount: i64 },
    Send { from: Customer, amount: i64 },
    SendMoreThanTheWalletHolds { from: Customer, amount: i64 },
    Pay { payer: Customer, price: i64 },
}

impl Action {
    pub fn moves_on(self) -> bool {
        !matches!(self, Self::TopUp { .. })
    }
}

pub fn next(step: u64, balances: Balances) -> Action {
    let (customer, spends) = match step % ROUND {
        0 => (Customer::First, SENT),
        1 => (Customer::Second, PRICE),
        2 => (Customer::Second, SENT),
        3 => (Customer::First, PRICE),
        4 => {
            return Action::SendMoreThanTheWalletHolds {
                from: Customer::First,
                amount: balances.first + 1,
            };
        }
        _ => (Customer::First, PRICE),
    };
    if balances.of(customer) < spends {
        return Action::TopUp {
            customer,
            amount: TOP_UP,
        };
    }
    if spends == SENT {
        Action::Send {
            from: customer,
            amount: SENT,
        }
    } else {
        Action::Pay {
            payer: customer,
            price: PRICE,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pace {
    pub interval: Duration,
    pub longest: Duration,
}

impl Pace {
    pub fn wait_after(self, failures: u32) -> Duration {
        let doubled = self
            .interval
            .checked_mul(2u32.saturating_pow(failures.min(20)))
            .unwrap_or(self.longest);
        doubled.min(self.longest.max(self.interval))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_business_number_of_a_member_is_its_number_in_nine_digits_and_the_check_digit() {
        assert_eq!(business_number_of(1).as_deref(), Some("0000000015"));
        assert_eq!(business_number_of(9001).as_deref(), Some("0000090012"));
        assert_eq!(
            business_number_of(999_999).map(|number| number.len()),
            Some(10)
        );
        assert_eq!(business_number_of(0), None);
        assert_eq!(business_number_of(1_000_000), None);
    }

    const RICH: Balances = Balances {
        first: 100_000,
        second: 100_000,
    };
    const EMPTY: Balances = Balances {
        first: 0,
        second: 0,
    };

    #[test]
    fn a_round_sends_pays_and_once_sends_more_than_the_wallet_holds() {
        let round: Vec<Action> = (0..6).map(|step| next(step, RICH)).collect();

        assert_eq!(
            round,
            [
                Action::Send {
                    from: Customer::First,
                    amount: SENT
                },
                Action::Pay {
                    payer: Customer::Second,
                    price: PRICE
                },
                Action::Send {
                    from: Customer::Second,
                    amount: SENT
                },
                Action::Pay {
                    payer: Customer::First,
                    price: PRICE
                },
                Action::SendMoreThanTheWalletHolds {
                    from: Customer::First,
                    amount: 100_001
                },
                Action::Pay {
                    payer: Customer::First,
                    price: PRICE
                },
            ]
        );
        assert_eq!(next(6, RICH), next(0, RICH));
    }

    #[test]
    fn a_customer_who_cannot_afford_the_step_tops_up_and_the_step_stays() {
        let action = next(1, EMPTY);

        assert_eq!(
            action,
            Action::TopUp {
                customer: Customer::Second,
                amount: TOP_UP
            }
        );
        assert!(!action.moves_on());
        assert!(next(1, RICH).moves_on());
    }

    #[test]
    fn the_refused_remittance_needs_no_money() {
        assert_eq!(
            next(4, EMPTY),
            Action::SendMoreThanTheWalletHolds {
                from: Customer::First,
                amount: 1
            }
        );
    }

    #[test]
    fn the_wait_doubles_with_every_failure_up_to_the_longest() {
        let pace = Pace {
            interval: Duration::from_secs(10),
            longest: Duration::from_secs(300),
        };

        let waits: Vec<u64> = [0, 1, 2, 3, 4, 5, 6, 40]
            .map(|failures| pace.wait_after(failures).as_secs())
            .to_vec();

        assert_eq!(waits, [10, 20, 40, 80, 160, 300, 300, 300]);
    }

    #[test]
    fn an_interval_above_the_longest_wait_is_kept() {
        let pace = Pace {
            interval: Duration::from_secs(600),
            longest: Duration::from_secs(300),
        };

        assert_eq!(pace.wait_after(0), Duration::from_secs(600));
        assert_eq!(pace.wait_after(3), Duration::from_secs(600));
    }
}
