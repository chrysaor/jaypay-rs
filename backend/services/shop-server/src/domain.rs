use std::time::SystemTime;

#[derive(Debug, PartialEq, Eq)]
pub struct Product {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub price: i64,
}

pub const CATALOGUE: [Product; 4] = [
    Product {
        id: "house-blend",
        name: "House blend, 200 g",
        description: "Whole beans, roasted on Tuesdays.",
        price: 14_000,
    },
    Product {
        id: "paper-filters",
        name: "Paper filters, 100 sheets",
        description: "Fits a cone dripper for one or two cups.",
        price: 4_500,
    },
    Product {
        id: "cone-dripper",
        name: "Ceramic cone dripper",
        description: "White glaze, with a handle.",
        price: 26_000,
    },
    Product {
        id: "pouring-kettle",
        name: "Pouring kettle, 600 ml",
        description: "A narrow spout for a slow pour.",
        price: 38_000,
    },
];

pub const MOST_OF_ONE_PRODUCT: u32 = 20;

#[derive(Debug, PartialEq, Eq)]
pub struct InvalidBasket;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub product: &'static Product,
    pub quantity: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Basket(Vec<Line>);

impl Basket {
    pub fn of(items: &[(String, u32)]) -> Result<Self, InvalidBasket> {
        let mut lines: Vec<Line> = Vec::new();
        for (product_id, quantity) in items {
            let product = CATALOGUE
                .iter()
                .find(|product| product.id == product_id)
                .ok_or(InvalidBasket)?;
            let twice = lines.iter().any(|line| line.product == product);
            if twice || !(1..=MOST_OF_ONE_PRODUCT).contains(quantity) {
                return Err(InvalidBasket);
            }
            lines.push(Line {
                product,
                quantity: *quantity,
            });
        }
        if lines.is_empty() {
            return Err(InvalidBasket);
        }
        Ok(Self(lines))
    }

    pub fn lines(&self) -> &[Line] {
        &self.0
    }

    pub fn total(&self) -> i64 {
        self.0
            .iter()
            .map(|line| line.product.price * i64::from(line.quantity))
            .sum()
    }

    pub fn name(&self) -> String {
        let first = self.0[0].product.name;
        match self.0.len() - 1 {
            0 => first.to_owned(),
            others => format!("{first} and {others} more"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SessionId(String);

impl SessionId {
    pub fn parse(value: &str) -> Option<Self> {
        let digits = value.strip_prefix("cs_")?;
        let random = digits.len() == 32
            && digits
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
        random.then(|| Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionStatus {
    Open,
    Paid,
    Failed,
    Expired,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    pub id: SessionId,
    pub order_id: String,
    pub amount: i64,
    pub status: SessionStatus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrderStatus {
    Pending,
    Paid,
    Failed,
    Expired,
}

#[derive(Debug, PartialEq, Eq)]
pub struct NotTheSessionOfTheOrder;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Order {
    pub id: String,
    pub basket: Basket,
    pub amount: i64,
    pub session: SessionId,
    pub status: OrderStatus,
    pub placed_at: SystemTime,
}

impl Order {
    pub fn is_for(&self, session: &Session) -> bool {
        session.id == self.session && session.order_id == self.id && session.amount == self.amount
    }

    pub fn settle(&mut self, session: &Session) -> Result<OrderStatus, NotTheSessionOfTheOrder> {
        if !self.is_for(session) {
            return Err(NotTheSessionOfTheOrder);
        }
        if self.status == OrderStatus::Pending {
            self.status = match session.status {
                SessionStatus::Open => OrderStatus::Pending,
                SessionStatus::Paid => OrderStatus::Paid,
                SessionStatus::Failed => OrderStatus::Failed,
                SessionStatus::Expired => OrderStatus::Expired,
            };
        }
        Ok(self.status)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(items: &[(&str, u32)]) -> Vec<(String, u32)> {
        items
            .iter()
            .map(|(id, quantity)| ((*id).to_owned(), *quantity))
            .collect()
    }

    fn session_id(digit: char) -> SessionId {
        SessionId::parse(&format!("cs_{}", digit.to_string().repeat(32))).unwrap()
    }

    fn order() -> Order {
        let basket = Basket::of(&items(&[("house-blend", 2)])).unwrap();
        Order {
            id: "order-1".to_owned(),
            amount: basket.total(),
            basket,
            session: session_id('a'),
            status: OrderStatus::Pending,
            placed_at: SystemTime::UNIX_EPOCH,
        }
    }

    fn session(status: SessionStatus) -> Session {
        Session {
            id: session_id('a'),
            order_id: "order-1".to_owned(),
            amount: 28_000,
            status,
        }
    }

    #[test]
    fn the_total_of_a_basket_comes_from_the_price_list() {
        let basket = Basket::of(&items(&[("house-blend", 2), ("paper-filters", 3)])).unwrap();

        assert_eq!(basket.total(), 2 * 14_000 + 3 * 4_500);
        assert_eq!(basket.name(), "House blend, 200 g and 1 more");
        assert_eq!(
            Basket::of(&items(&[("cone-dripper", 1)])).unwrap().name(),
            "Ceramic cone dripper"
        );
    }

    #[test]
    fn a_basket_holds_known_products_once_each_in_a_quantity_from_1_to_20() {
        for refused in [
            items(&[]),
            items(&[("gold-bar", 1)]),
            items(&[("house-blend", 0)]),
            items(&[("house-blend", 21)]),
            items(&[("house-blend", 1), ("house-blend", 1)]),
        ] {
            assert_eq!(Basket::of(&refused), Err(InvalidBasket), "{refused:?}");
        }
        assert!(Basket::of(&items(&[("house-blend", 20)])).is_ok());
    }

    #[test]
    fn the_largest_basket_stays_under_what_jaypay_takes_in_one_payment() {
        let everything: Vec<(String, u32)> = CATALOGUE
            .iter()
            .map(|product| (product.id.to_owned(), MOST_OF_ONE_PRODUCT))
            .collect();

        assert!(Basket::of(&everything).unwrap().total() <= 10_000_000);
    }

    #[test]
    fn a_session_id_is_cs_and_32_lowercase_hex_digits() {
        assert!(SessionId::parse(&format!("cs_{}", "0123456789abcdef".repeat(2))).is_some());
        for refused in [
            "",
            "cs_",
            "cs_1",
            &format!("cs_{}", "A".repeat(32)),
            &format!("cs_{}/", "a".repeat(31)),
            &format!("xx_{}", "a".repeat(32)),
            &format!("cs_{}", "a".repeat(33)),
        ] {
            assert_eq!(SessionId::parse(refused), None, "{refused}");
        }
    }

    #[test]
    fn an_order_takes_the_status_of_its_session() {
        for (answered, expected) in [
            (SessionStatus::Open, OrderStatus::Pending),
            (SessionStatus::Paid, OrderStatus::Paid),
            (SessionStatus::Failed, OrderStatus::Failed),
            (SessionStatus::Expired, OrderStatus::Expired),
        ] {
            let mut order = order();

            assert_eq!(order.settle(&session(answered)), Ok(expected));
            assert_eq!(order.status, expected);
        }
    }

    #[test]
    fn a_paid_session_of_another_order_amount_or_id_completes_nothing() {
        let paid = session(SessionStatus::Paid);
        for other in [
            Session {
                id: session_id('b'),
                ..paid.clone()
            },
            Session {
                order_id: "order-2".to_owned(),
                ..paid.clone()
            },
            Session {
                amount: 100,
                ..paid.clone()
            },
        ] {
            let mut order = order();

            assert_eq!(order.settle(&other), Err(NotTheSessionOfTheOrder));
            assert_eq!(order.status, OrderStatus::Pending);
        }
    }

    #[test]
    fn an_order_that_is_over_keeps_its_status() {
        let mut order = order();
        order.settle(&session(SessionStatus::Paid)).unwrap();

        assert_eq!(
            order.settle(&session(SessionStatus::Expired)),
            Ok(OrderStatus::Paid)
        );
    }
}
