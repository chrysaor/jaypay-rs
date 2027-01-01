export type Field = { name: string; type: string; what: string }

export const merchantLimitPerMinute = 120
export const checkoutRateLimit = `Compose has no rate limit. In Kubernetes, both checkout endpoints share a limit of ${String(merchantLimitPerMinute)} requests per minute per client address.`

export const checkoutRetry = 'Retry with the same orderId, amount, orderName and returnUrl to get the original session.'

export const scopes = [
  { name: 'CHECKOUT', what: 'Opens and reads checkout sessions. The only scope a shop needs to take payments.' },
  { name: 'READ', what: 'Reads the merchant, its payments, payouts, reconciliation and refunds.' },
  { name: 'REFUND', what: 'Asks for a refund.' },
  { name: 'WEBHOOK', what: 'Manages the webhook endpoints and the deliveries. A key gets it only when it is asked for by name.' },
]

export const apiKeyFields: Field[] = [
  { name: 'keyId', type: 'number', what: 'The id of the key. Logs and records name a key by it.' },
  { name: 'prefix', type: 'string', what: 'The first 11 characters of the key, to tell keys apart.' },
  { name: 'scopes', type: 'list of string', what: 'What the key may do.' },
  { name: 'createdAt', type: 'time', what: 'When the key was created.' },
  { name: 'revokedAt', type: 'time or null', what: 'When the key was revoked. A revoked key is refused from the next request on.' },
]

const sessionRequest: Field[] = [
  { name: 'orderId', type: 'string', what: 'The id of the order at the shop, 1 to 64 letters, digits, - or _. One order has one session.' },
  { name: 'amount', type: 'number', what: 'A whole number of won from 1 to 10000000. The server of the shop works it out from its own prices.' },
  { name: 'orderName', type: 'string', what: 'What the member pays for, 1 to 100 characters, shown on the checkout screen.' },
  { name: 'returnUrl', type: 'string', what: 'Where JayPay sends the member afterwards. https, or http://localhost or http://127.0.0.1 for development.' },
]

export const sessionFields: Field[] = [
  { name: 'sessionId', type: 'string', what: 'cs_ and 32 hex digits. The shop keeps it with the order.' },
  { name: 'merchantId', type: 'string', what: 'The merchant of the key.' },
  { name: 'orderId', type: 'string', what: 'As sent.' },
  { name: 'orderName', type: 'string', what: 'As sent.' },
  { name: 'amount', type: 'number', what: 'As sent.' },
  { name: 'returnUrl', type: 'string', what: 'As sent. JayPay adds sessionId to its query when it sends the member back.' },
  { name: 'status', type: 'string', what: 'OPEN, PAID, FAILED or EXPIRED, see below.' },
  { name: 'paymentId', type: 'number or null', what: 'The payment of a PAID session.' },
  { name: 'paymentPublicId', type: 'string or null', what: 'pay_ and 32 hex digits: the id of that payment to show and to search by, null without a payment. A client must not rely on it yet, since a payment made before release 0.20.0 gets one later.' },
  { name: 'paymentStatus', type: 'string or null', what: 'REQUESTED, PAID, FAILED or SETTLED: the status of the payment the session took, null without one. SETTLED once JayPay paid the merchant out, while status stays PAID.' },
  { name: 'createdAt', type: 'time', what: 'When the session was opened.' },
  { name: 'expiresAt', type: 'time', what: '15 minutes after createdAt.' },
]

export const sessionStatuses = [
  { name: 'OPEN', what: 'Nobody approved yet. Ask again later, or let the order lapse with the session.' },
  { name: 'PAID', what: 'The member approved and the amount left the wallet. Complete the order.' },
  { name: 'FAILED', what: 'The approval failed for good, for example for a balance below the amount. Open another session with a new orderId.' },
  { name: 'EXPIRED', what: 'Nobody approved within 15 minutes. Open another session with a new orderId.' },
]

export const endpoints = [
  {
    method: 'POST',
    path: '/checkout/sessions',
    what: `Opens a checkout session for one order. ${checkoutRetry}`,
    request: sessionRequest,
  },
  {
    method: 'GET',
    path: '/checkout/sessions/{sessionId}',
    what: 'Reads a session of the merchant of the key. This is how the server of the shop learns whether the order is paid.',
    request: [] as Field[],
  },
]

export const orderExample = {
  orderId: 'order-1001',
  amount: 18500,
  orderName: 'Two bags of beans',
  returnUrl: 'https://shop.example/orders/return?orderId=order-1001',
}

export const sessionExample = {
  sessionId: `cs_${'0a'.repeat(16)}`,
  merchantId: '7',
  ...orderExample,
  status: 'OPEN',
  paymentId: null,
  paymentPublicId: null,
  paymentStatus: null,
  createdAt: '2026-12-07T01:00:00Z',
  expiresAt: '2026-12-07T01:15:00Z',
}

export const errors = [
  { code: 'INVALID_API_KEY', status: 401, when: 'No key, a malformed, unknown or revoked key, or more than one Authorization header.', then: 'Check that the server sends the key it holds as Authorization: Bearer. After a rotation, give the server the new key.' },
  { code: 'API_KEY_SCOPE_MISSING', status: 403, when: 'The key lacks the scope of the request.', then: 'Create a key with the scope, CHECKOUT for the checkout sessions.' },
  { code: 'INVALID_ORDER_ID', status: 400, when: 'orderId is not 1 to 64 letters, digits, - or _.', then: 'Send an id of that form.' },
  { code: 'INVALID_AMOUNT', status: 400, when: 'amount is not a whole number of won from 1 to 10000000.', then: 'Send the amount as a number without a fraction.' },
  { code: 'INVALID_ORDER_NAME', status: 400, when: 'orderName is empty or longer than 100 characters.', then: 'Shorten the name.' },
  { code: 'INVALID_RETURN_URL', status: 400, when: 'returnUrl is not https, and not http://localhost or http://127.0.0.1, or holds a user name or a backslash.', then: 'Send the https address of the shop.' },
  { code: 'INVALID_REQUEST', status: 400, when: 'The body is not JSON of the fields above, or the Content-Type is not application/json.', then: 'Send the four fields as JSON.' },
  { code: 'ORDER_ID_REUSED', status: 409, when: 'The orderId already has a session with a different amount, orderName or returnUrl.', then: 'Use a new orderId for a changed order.' },
  { code: 'MERCHANT_SUSPENDED', status: 400, when: 'JayPay switched the merchant off, so it takes no payments.', then: 'Ask JayPay. The reason is in the merchant console.' },
  { code: 'SESSION_NOT_FOUND', status: 404, when: 'No session of this merchant has the id.', then: 'Read the session with the key of the merchant that opened it.' },
]

export const webhookEvents = [
  { name: 'refund.created', what: 'A refund was asked for, or approved after it waited for approval.' },
  { name: 'refund.awaiting_approval', what: 'A refund waits for the approval of a second operator.' },
  { name: 'refund.succeeded', what: 'The money of a refund went back to the member.' },
  { name: 'refund.refused', what: 'A refund was refused.' },
]
