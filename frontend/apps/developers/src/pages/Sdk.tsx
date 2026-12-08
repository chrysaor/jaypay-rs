import merchantServer from '../../../../packages/checkout/src/examples/merchantServer.ts?raw'
import shopPage from '../../../../packages/checkout/src/examples/shopPage.ts?raw'
import webhookReceiver from '../../../../packages/checkout/src/examples/webhookReceiver.ts?raw'
import { Code } from '../Code'

function published(source: string) {
  return source.replaceAll("'../index'", "'@jaypay/checkout'").replaceAll("'../server'", "'@jaypay/checkout/server'")
}

export function Sdk() {
  return (
    <article>
      <h1>The SDK</h1>
      <p>
        <code>@jaypay/checkout</code> is the package of the four steps for TypeScript and JavaScript. It has two entries, so that the code that holds the
        API key never reaches a browser bundle.
      </p>
      <table>
        <caption>The entries of the package</caption>
        <thead>
          <tr>
            <th scope="col">Entry</th>
            <th scope="col">Runs in</th>
            <th scope="col">Exports</th>
          </tr>
        </thead>
        <tbody>
          <tr>
            <td>
              <code>@jaypay/checkout</code>
            </td>
            <td>The browser</td>
            <td>
              <code>redirectToCheckout</code>, <code>checkoutUrl</code>, <code>returnedSessionId</code>
            </td>
          </tr>
          <tr>
            <td>
              <code>@jaypay/checkout/server</code>
            </td>
            <td>The server of the merchant, Node 24 or newer</td>
            <td>
              <code>createSession</code>, <code>findSession</code>, <code>paidFor</code>, <code>webhookIsGenuine</code>
            </td>
          </tr>
        </tbody>
      </table>
      <p className="note">
        The package has its own version, listed in its README, and is not published to a registry. It lives in the JayPay repository under <code>frontend/packages/checkout</code>, and a server in
        another language calls the two endpoints itself.
      </p>

      <h2>On the server</h2>
      <p>
        The server reads the key from its environment, opens the session and completes an order only when <code>paidFor</code> is true for the session it
        opened for that order.
      </p>
      <Code label="The server of a shop">{published(merchantServer)}</Code>

      <h2>On the page</h2>
      <p>
        The page asks its own server for the order, goes to the checkout address the server answered, and after the return asks its server whether the
        order is paid.
      </p>
      <Code label="The page of a shop">{published(shopPage)}</Code>

      <h2>A webhook receiver</h2>
      <p>The receiver checks the signature over the raw body, and handles an event once.</p>
      <Code label="A webhook receiver">{published(webhookReceiver)}</Code>

      <h2>What the package guards</h2>
      <ul>
        <li>
          It sends the key only over <code>https</code>, or to this machine for development, follows no redirect, and removes the key from every error it
          throws.
        </li>
        <li>It goes only to an https checkout address, or to one of this machine.</li>
        <li>It ignores a field of a session it does not know, so a later release of JayPay breaks no shop.</li>
        <li>
          A session carries <code>paymentStatus</code>, which turns <code>SETTLED</code> once JayPay paid the merchant out, while <code>status</code> stays{' '}
          <code>PAID</code>. <code>paidFor</code> does not read it.
        </li>
      </ul>
    </article>
  )
}
