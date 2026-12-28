# JayPay for customers

## customer-sign-up | How do I create a JayPay account?

Also asked　Where do I sign up?

From **Sign in to JayPay**, select **Create an account**. Enter your name, email, password and address and choose **Create account**. The form asks for at least 12 password characters, including an upper-case letter, a lower-case letter, a digit and a symbol. After registration, save the displayed membership ID and sign in with your registered email and password. The first sign-in opens **Bank account**. Link a bank account there: a new account cannot add, send, receive or pay money until one is linked. If you see “An account with this email address already exists.”, use the existing account's sign-in flow. [Sign-up screen](../../../frontend/apps/web/src/screens/SignUp.tsx) · [Sign-up error test](../../../frontend/apps/web/src/screens/SignUp.test.tsx)

## customer-sign-in | How do I sign in or restart sign-in?

Also asked　I cannot log in. What can I do?

Choose **Sign in** on the JayPay sign-in page. Continue on the sign-in page that JayPay opens. If you return to an error on **Sign in to JayPay**, read the message and use the **Sign in** button on that screen to start a new attempt. The hosted checkout also opens sign-in when you start it while signed out. [Sign-in screen](../../../frontend/apps/web/src/screens/SignIn.tsx) · [Customer site routes](../../../frontend/apps/web/README.md)

## customer-bank-account | How do I link my bank account?

Also asked　Do I need a bank account to add money?

Open **Bank account**. In **Link a bank account**, enter **Bank name** and **Account number** and choose **Link account**. Confirm that the **Linked account** card shows your bank and **Linked** status before adding money. Until an account is linked, every page shows “Link a bank account to start. You can add, send, receive and pay money once it is linked.” and JayPay refuses adding, sending, receiving and paying. The notice goes away once the account is linked. Keep the account number inside the signed-in site. [Bank account screen](../../../frontend/apps/web/src/screens/BankAccount.tsx)

## customer-top-up | How do I add money to my wallet?

Also asked　How does a top-up work? Where does the money come from?

Link a bank account and then open **Wallet**. Under **Add money**, enter a positive whole-won amount and choose **Add money**. JayPay requests money from your linked bank account. “Asking your bank for {amount}.” means the request is pending. Wait for “Added {amount} to your wallet.” before relying on the increased balance. If you see “Link a bank account first. The money comes from it.”, register your account on **Bank account** first. [Wallet screen](../../../frontend/apps/web/src/screens/Wallet.tsx)

## customer-top-up-pending | What should I do if my top-up is still pending or its return is being checked?

Also asked　My bank charged me but my wallet is still empty. What now?

While the request is pending, **Wallet** checks for an outcome and disables **Add money**. “The top-up of {amount} failed and its return is still being checked.” means the return has yet to be confirmed. “Your bank refused the top-up of {amount} but may have taken the money. We are checking it, and nothing was added yet.” means the bank movement is uncertain. Check **History** and the bank record before starting another top-up. If the records disagree, contact support with the time and amount. [Wallet statuses](../../../frontend/apps/web/src/screens/Wallet.tsx) · [History screen](../../../frontend/apps/web/src/screens/History.tsx)

## customer-amount | What amounts can I enter, and what if the wallet balance is too low?

Also asked　How much can I add? Why is Pay disabled?

**Add money**, **Send money** and **Pay** accept a whole number of won starting at one. That form setting describes the input format. Check the screen for the outcome or any service refusal after submission. When a payment or remittance is declined because the wallet holds too little, check **Wallet** and the amount before attempting another payment. At checkout, the **Pay** button is disabled when the balance shown is below the order price. [Wallet form](../../../frontend/apps/web/src/screens/Wallet.tsx) · [Send form](../../../frontend/apps/web/src/screens/Send.tsx) · [Pay form](../../../frontend/apps/web/src/screens/Pay.tsx) · [Checkout balance check](../../../frontend/apps/web/src/screens/Checkout.tsx)

## customer-history | Where can I find my wallet and payment history?

Also asked　Where did my money go?

Open **History** to see top-ups, transfers sent and received, and payments with their amounts, times and outcomes. The most recent entries appear first. Use **Older**, **Newer** or **Newest** to change pages. A source that fails to load displays an error and other available entries can still appear, so reread the affected result before assuming it is absent. [History screen](../../../frontend/apps/web/src/screens/History.tsx) · [Customer history behavior](../../../frontend/apps/web/README.md)

## customer-send-money | How do I send money to a JayPay member or a bank account?

Also asked　Can I send money to a bank account?

Open **Send**. Choose **JayPay member** and enter the recipient membership ID, then check the displayed recipient name. If you see “This is your own ID. Send money to another member.”, enter the intended member's ID. A message that ends with “can receive money. A member receives money once it has linked a bank account.” means the ID is wrong or the recipient has not linked a bank account yet: check the ID or ask the recipient to link one. If you see “Link a bank account first. You can send money once it is linked.”, link your own account under **Bank account** and send again. For a bank transfer, choose **Bank account** and fill in the bank name and account number. Check the recipient and amount before choosing **Send money**. [Send screen](../../../frontend/apps/web/src/screens/Send.tsx)

## customer-transfer-status | Did my transfer complete or return to my wallet?

Also asked　The other person did not receive the transfer. What should I check?

“Sent {amount} to {recipient}.” reports a completed transfer. “The money could not be delivered to {recipient}. {amount} is back in your wallet.” reports that JayPay returned an undelivered transfer to the wallet. For a bank transfer that says it left the wallet and the bank has yet to confirm it, check **History** for the outcome and avoid starting the same transfer again while it is unconfirmed. [Transfer messages](../../../frontend/apps/web/src/screens/Send.tsx) · [History screen](../../../frontend/apps/web/src/screens/History.tsx)

## customer-pay-merchant | How do I pay a merchant from JayPay?

Also asked　How do I pay a store?

Open **Pay**, search by name in **Find a merchant**, then select the intended merchant under **Merchant**. If names repeat, check the ID shown in the choice. Enter the amount and choose **Pay**. **Payment approved** shows the payment ID, amount and merchant. If you see “Link a bank account first. You can pay once it is linked.”, link an account under **Bank account** and pay again. Nothing left your wallet. Open **History** if you need to check the outcome later. [Pay screen](../../../frontend/apps/web/src/screens/Pay.tsx) · [History screen](../../../frontend/apps/web/src/screens/History.tsx)

## customer-checkout | How do I pay a shop order in the hosted checkout?

Also asked　How do I pay for an online order?

In the shop, choose **Pay with JayPay**. Sign in if prompted, then review **Order**, **Amount** and **Your balance** on the JayPay page before selecting **Pay**. If you see “Link a bank account first. You can pay once it is linked.”, use **Link a bank account** on that page, link an account and reopen the checkout before it expires. If you have too little in your wallet and the checkout is still open, use **Add money to your wallet** and reopen the checkout before it expires. Once **Payment approved** appears, use **Return to the shop** or wait for the return when a return link is available. The shop then checks the payment status. [Shop basket](../../../frontend/apps/shop/src/screens/Shop.tsx) · [Checkout screen](../../../frontend/apps/web/src/screens/Checkout.tsx)

## customer-checkout-errors | What should I do if the checkout expired or the shop cannot confirm payment?

Also asked　Can I pay again if I closed the checkout?

If JayPay says “This checkout expired before it was paid. Return to the shop and order again.”, return and open a new checkout from the shop. An already paid checkout displays its payment ID. If the shop says “We do not know yet whether the order is paid”, use **Ask again** to check the existing order status before attempting another purchase. **Order complete** means the shop confirmed payment with JayPay. **Pay again** creates another order and can appear even for “The order is not paid” (`PENDING`). Check the original order first. Do not pay again while the session is `OPEN` or the result is uncertain. Only start a replacement after confirming `FAILED` or `EXPIRED`. [Checkout outcomes](../../../frontend/apps/web/src/screens/Checkout.tsx) · [Shop return screen](../../../frontend/apps/shop/src/screens/Return.tsx)

## customer-partner-sign-in | How do I try partner sign-in with my JayPay account?

Also asked　Can I sign in to another site with JayPay?

On the partner test site, under **Sign in with your JayPay account**, choose **Sign in over OIDC** or **Sign in over SAML** for the flow you are testing. After sign-in the site displays **Signed in over OIDC** or **Signed in over SAML** and a **Claims in the ID token** table. **Not sent** means the displayed claim was absent. Keep the claim values private when sharing a test result. [Partner sign-in choices](../../../frontend/apps/partner/src/screens/SignIn.tsx) · [Partner claims screen](../../../frontend/apps/partner/src/screens/Claims.tsx)

## customer-refund-request | How do I request a refund?

Contact the shop with the order number, payment time and amount. The merchant starts the request in **Refunds**. A payment marked **Done** in **History** tells you about the payment. Ask the merchant separately whether a refund was requested. [JayPay](../../../frontend/apps/web/src/merchant/Refunds.tsx) · [API](../../../docs/flow-states.md)

## customer-refund-window | Is there a refund deadline?

How long do I have to ask for a refund? Contact the shop promptly. In this version, the usual merchant request window runs for 180 days from the time of payment. After that, the merchant can receive `REFUND_WINDOW_EXPIRED`. The window alone does not guarantee approval or specify when funds arrive. Ask the shop to check the individual order, including any exception. [JayPay](../../../frontend/apps/web/src/merchant/Refunds.tsx) · [API](../../../docs/flow-states.md) · [RefundPolicy](../../../backend/services/payment-service/src/domain.rs) · [180](../../../deploy/envs/prod/service/payment-service.yaml)

## customer-refund-arrival | When will I get my money back?

How long does a refund take? This flow gives no fixed arrival time. Ask the shop to check the refund status. `REQUESTED` records a request and `AWAITING_APPROVAL` waits for review. For `SUCCEEDED`, check your JayPay wallet balance. If it does not match, ask the shop to investigate using the refund ID. [JayPay](../../../frontend/apps/web/src/merchant/Refunds.tsx) · [API](../../../docs/flow-states.md)

## customer-refund-partial | Can I get a partial refund?

The shop can request a whole-won amount up to the remaining refundable amount. Ask the shop to check previous refunds and the amount still available. A request may be refused or require approval. [JayPay](../../../frontend/apps/web/src/merchant/Refunds.tsx) · [API](../../../docs/flow-states.md)

## customer-confirmation | Did I pay twice?

Check **History** for the shop, times and amounts. **Being confirmed** or **Being checked by support** means the outcome still needs checking. Avoid another purchase while uncertain. If you see two completed payments for one order, ask the shop to match both records to the order before requesting a refund. [JayPay](../../../frontend/apps/web/src/screens/History.tsx) · [API](../../../docs/flow-states.md)
