use std::{collections::VecDeque, sync::Mutex, time::SystemTime};

use uuid::Uuid;

use crate::domain::{Basket, Order, OrderStatus, Session, SessionId, SessionStatus};

pub const ORDERS_REMEMBERED: usize = 500;

#[derive(Debug, PartialEq, Eq)]
pub struct NotAnswered;

#[derive(Debug, PartialEq, Eq)]
pub struct NewSession<'a> {
    pub order_id: &'a str,
    pub amount: i64,
    pub order_name: &'a str,
    pub return_url: &'a str,
}

pub trait JayPay {
    fn open(
        &self,
        session: &NewSession<'_>,
    ) -> impl Future<Output = Result<Session, NotAnswered>> + Send;

    fn find(&self, id: &SessionId) -> impl Future<Output = Result<Session, NotAnswered>> + Send;
}

#[derive(Clone, Debug)]
pub struct Addresses {
    pub shop: String,
    pub jaypay_site: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum NotPlaced {
    InvalidBasket,
    CheckoutNotOpened,
}

#[derive(Debug, PartialEq, Eq)]
pub enum NotConfirmed {
    OrderNotFound,
    AnotherSession,
    JayPayNotAnswered,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Placed {
    pub order: Order,
    pub checkout_url: String,
}

pub struct Shop<J> {
    jaypay: J,
    addresses: Addresses,
    orders: Mutex<VecDeque<Order>>,
}

impl<J: JayPay + Sync> Shop<J> {
    pub fn new(jaypay: J, addresses: Addresses) -> Self {
        Self {
            jaypay,
            addresses,
            orders: Mutex::new(VecDeque::new()),
        }
    }

    pub async fn place(&self, items: &[(String, u32)]) -> Result<Placed, NotPlaced> {
        let basket = Basket::of(items).map_err(|_| NotPlaced::InvalidBasket)?;
        let id = format!("order-{}", Uuid::new_v4().simple());
        let amount = basket.total();
        let session = self
            .jaypay
            .open(&NewSession {
                order_id: &id,
                amount,
                order_name: &basket.name(),
                return_url: &format!("{}/orders/return?orderId={id}", self.addresses.shop),
            })
            .await
            .map_err(|_| NotPlaced::CheckoutNotOpened)?;
        let order = Order {
            id,
            basket,
            amount,
            session: session.id.clone(),
            status: OrderStatus::Pending,
            placed_at: SystemTime::now(),
        };
        if !order.is_for(&session) || session.status != SessionStatus::Open {
            return Err(NotPlaced::CheckoutNotOpened);
        }
        let checkout_url = format!(
            "{}/checkout/{}",
            self.addresses.jaypay_site,
            order.session.as_str()
        );
        let mut orders = self.orders.lock().expect("no holder of the orders panics");
        orders.push_front(order.clone());
        orders.truncate(ORDERS_REMEMBERED);
        Ok(Placed {
            order,
            checkout_url,
        })
    }

    pub async fn confirm(&self, order_id: &str, returned: &str) -> Result<Order, NotConfirmed> {
        let session_id = {
            let orders = self.orders.lock().expect("no holder of the orders panics");
            let order = orders
                .iter()
                .find(|order| order.id == order_id)
                .ok_or(NotConfirmed::OrderNotFound)?;
            if SessionId::parse(returned).as_ref() != Some(&order.session) {
                return Err(NotConfirmed::AnotherSession);
            }
            if order.status != OrderStatus::Pending {
                return Ok(order.clone());
            }
            order.session.clone()
        };
        let session = self
            .jaypay
            .find(&session_id)
            .await
            .map_err(|_| NotConfirmed::JayPayNotAnswered)?;
        let mut orders = self.orders.lock().expect("no holder of the orders panics");
        let order = orders
            .iter_mut()
            .find(|order| order.id == order_id)
            .ok_or(NotConfirmed::OrderNotFound)?;
        order
            .settle(&session)
            .map_err(|_| NotConfirmed::AnotherSession)?;
        Ok(order.clone())
    }

    pub fn orders(&self) -> Vec<Order> {
        self.orders
            .lock()
            .expect("no holder of the orders panics")
            .iter()
            .cloned()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    #[derive(Default)]
    struct Counter(AtomicU32);

    impl JayPay for Counter {
        async fn open(&self, session: &NewSession<'_>) -> Result<Session, NotAnswered> {
            let number = self.0.fetch_add(1, Ordering::Relaxed);
            Ok(Session {
                id: SessionId::parse(&format!("cs_{number:032x}")).unwrap(),
                order_id: session.order_id.to_owned(),
                amount: session.amount,
                status: SessionStatus::Open,
            })
        }

        async fn find(&self, _id: &SessionId) -> Result<Session, NotAnswered> {
            Err(NotAnswered)
        }
    }

    fn block_on<F: Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(future)
    }

    #[test]
    fn remembers_the_newest_500_orders() {
        let shop = Shop::new(
            Counter::default(),
            Addresses {
                shop: "https://shop.example".to_owned(),
                jaypay_site: "https://jaypay.example".to_owned(),
            },
        );
        let items = [("paper-filters".to_owned(), 1)];
        let first = block_on(shop.place(&items)).unwrap().order;
        let mut last = first.clone();
        for _ in 0..ORDERS_REMEMBERED {
            last = block_on(shop.place(&items)).unwrap().order;
        }

        let orders = shop.orders();

        assert_eq!(orders.len(), ORDERS_REMEMBERED);
        assert_eq!(orders[0], last);
        assert!(orders.iter().all(|order| order.id != first.id));
        assert_eq!(
            block_on(shop.confirm(&first.id, first.session.as_str())),
            Err(NotConfirmed::OrderNotFound)
        );
    }
}
