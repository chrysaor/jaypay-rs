import { Link } from 'react-router'
import { siteAddresses } from '../console'
import { webhookEvents } from '../reference'

export function Webhooks() {
  const webhooks = `${siteAddresses().console}/webhooks`

  return (
    <article>
      <h1>Webhooks</h1>
      <p>
        JayPay tells a merchant about its refunds with a signed <code>POST</code> to each endpoint the merchant registered on the{' '}
        <a href={webhooks}>webhooks screen of the merchant console</a>. An endpoint is an <code>https</code> address of a public host. Nothing is sent yet
        when a checkout session is paid: read the session for that.
      </p>

      <h2>Events</h2>
      <table>
        <caption>The type of an event</caption>
        <thead>
          <tr>
            <th scope="col">Type</th>
            <th scope="col">When</th>
          </tr>
        </thead>
        <tbody>
          {webhookEvents.map((event) => (
            <tr key={event.name}>
              <td>
                <code>{event.name}</code>
              </td>
              <td>{event.what}</td>
            </tr>
          ))}
        </tbody>
      </table>
      <p>
        The body is JSON with <code>id</code>, <code>type</code>, <code>createdAt</code> and <code>data</code>, which holds the refund and its payment.
      </p>

      <h2>The signing secret</h2>
      <p>
        Registering an endpoint shows its signing secret, <code>whsec_</code> and 64 hex characters, once. Keep it on your server like an API key. Rotating
        it shows a new one, and for 24 hours JayPay signs every request with both, so the receiver keeps working while it takes the new one.
      </p>

      <h2>Verify every request</h2>
      <ol>
        <li>
          Read the header <code>JayPay-Signature</code>. It holds <code>t=</code>, the time of signing in Unix seconds, and one or two <code>v1=</code>,
          each a signature, separated by commas.
        </li>
        <li>
          Refuse the request when <code>t</code> is more than 5 minutes away from your clock, so an old request sent again is not taken.
        </li>
        <li>
          Compute HMAC-SHA256 with the whole signing secret as the key over <code>t</code>, a <code>.</code> and the raw body as it arrived, before any
          parsing, and write it as lowercase hex.
        </li>
        <li>
          Take the request when the result equals any <code>v1</code>, compared in constant time, and answer a 2xx status. Answer anything else and JayPay
          tries again.
        </li>
        <li>
          Keep the header <code>JayPay-Event-Id</code> and do nothing for an id you have handled, because a request can arrive more than once.
        </li>
      </ol>
      <p>
        <code>webhookIsGenuine</code> of the SDK does steps 1 to 4, see <Link to="/sdk">The SDK</Link>.
      </p>

      <h2>Delivery</h2>
      <p>
        A request waits 10 seconds for the answer. Any answer that is not 2xx, and no answer, is tried again after 30 seconds, doubling up to an hour, and
        the twelfth failure ends it. Events can arrive out of order. The console lists the deliveries and sends one again.
      </p>
    </article>
  )
}
