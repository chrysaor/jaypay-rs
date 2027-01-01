import { Link } from 'react-router'
import { Code } from '../Code'
import { siteAddresses } from '../console'
import { checkoutRateLimit, orderExample, sessionExample } from '../reference'

export function Start() {
  const { api, console: merchantConsole } = siteAddresses()
  const open = [
    `curl -X POST "${api}/checkout/sessions" \\`,
    '  -H "Authorization: Bearer $JAYPAY_API_KEY" \\',
    '  -H "Content-Type: application/json" \\',
    `  -d '${JSON.stringify(orderExample)}'`,
  ].join('\n')
  const read = [`curl "${api}/checkout/sessions/${sessionExample.sessionId}" \\`, '  -H "Authorization: Bearer $JAYPAY_API_KEY"'].join('\n')

  return (
    <article>
      <h1>Take a payment</h1>
      <p>
        A shop takes a JayPay payment in four steps. The member approves the payment on a screen of JayPay, reached by a redirect, and the server of the
        shop reads the result from JayPay.
      </p>

      <h2>Before you start</h2>
      <ul>
        <li>A JayPay account that JayPay made a corporate account. That account is the merchant.</li>
        <li>
          An API key with the scope <code>CHECKOUT</code>, created in the <a href={`${merchantConsole}/api-keys`}>merchant console</a>. See{' '}
          <Link to="/api-keys">API keys</Link>.
        </li>
        <li>A server of your own that holds the key. A page in a browser never holds it.</li>
      </ul>
      <h2>Where to send requests</h2>
      <p>
        Send both checkout requests from your server to <code>{api}</code> with <code>Authorization: Bearer &lt;key&gt;</code>. A customer token cannot
        replace the API key.
      </p>
      <ul>
        <li>
          Locally, read the documentation at <code>http://localhost:8099</code> and call <code>http://localhost:8090/api/payment</code>.
        </li>
        <li>
          When the documentation runs at <code>https://developers.&lt;zone&gt;</code>, call <code>https://app.&lt;zone&gt;/api/payment</code> in the same
          environment.
        </li>
      </ul>
      <p>{checkoutRateLimit}</p>

      <h2>1. Open a checkout session on your server</h2>
      <p>
        The server works out the amount from its own prices, never from what the page sent, and opens one session for the order. The answer is the session,
        see <Link to="/checkout-sessions">Checkout sessions</Link>.
      </p>
      <Code label="Open a session">{open}</Code>
      <Code label="The answer">{JSON.stringify(sessionExample, null, 2)}</Code>

      <h2>2. Send the member to the checkout screen</h2>
      <p>
        The checkout screen of a session is <code>/checkout/&lt;sessionId&gt;</code> of the JayPay site. The member signs in there, sees the shop, the order
        and the amount, and approves. The shop never sees the sign-in.
      </p>

      <h2>3. Take the member back</h2>
      <p>
        JayPay sends the member to the <code>returnUrl</code> of the session and adds <code>sessionId</code> to its query. A member who leaves the checkout
        screen returns the same way, with a session that is still <code>OPEN</code>.
      </p>

      <h2>4. Read the result on your server</h2>
      <p>
        The server reads the session with its key and completes the order only when the session is the one it opened for this order, its{' '}
        <code>status</code> is <code>PAID</code>, and its <code>orderId</code> and <code>amount</code> are those of the order.
      </p>
      <Code label="Read a session">{read}</Code>

      <p className="note">
        Anyone can type the return address of a shop, with any <code>sessionId</code>, without paying. The return only tells the page that it is time to
        ask. The server decides, by reading the session from JayPay.
      </p>

      <h2>What JayPay does not do yet</h2>
      <ul>
        <li>
          Nothing calls your server when a session is paid. Read the session after the return, and again later for an order whose member never returned.{' '}
          <Link to="/webhooks">Webhooks</Link> tell you about refunds.
        </li>
        <li>
          A key reaches only the two endpoints of the checkout sessions from outside. The payments, refunds and webhook endpoints of a merchant are managed
          in the <Link to="/account">merchant console</Link>.
        </li>
      </ul>
    </article>
  )
}
