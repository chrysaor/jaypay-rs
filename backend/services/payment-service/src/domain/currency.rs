#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Currency {
    Krw,
}

impl Currency {
    pub const ALL: [Self; 1] = [Self::Krw];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Krw => "KRW",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|currency| currency.as_str() == value)
    }
}
