# frontend-shop

The demo shop, Third Shelf Coffee Goods, a React app that nginx serves as static files. It stands for the site of a company outside JayPay that takes JayPay payments. The browser reaches it and [shop-server](../../../docs/services.md#shop-server) through the [gateway](../../../docs/services.md#gateway), on a listener that reaches no JayPay service.

## What it does

The page uses `@jaypay/checkout` and nothing else of JayPay: not the client of `@jaypay/api`, no sign-in and no API key. It calls only `/api/` of its own origin, which the gateway forwards to shop-server.

- `/` lists the products and keeps a basket. Pay with JayPay sends the product ids and quantities to `POST /api/orders`, never a price, and goes to the checkout address the server answered, `/checkout/<sessionId>` of the customer site.
- `/orders/return` is where JayPay sends the member back. The page asks `POST /api/orders/{orderId}/confirm` and shows what the server answered. The address alone completes nothing, because anyone can type it.
- `/orders` lists the orders the server remembers.

[frontend/README.md](../../README.md#demo-shop) has the screens in detail.
