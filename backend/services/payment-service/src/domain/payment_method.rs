#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaymentMethod {
    Wallet,
}

impl PaymentMethod {
    pub const ALL: [Self; 1] = [Self::Wallet];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Wallet => "WALLET",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|method| method.as_str() == value)
    }
}
