import { Code, Fields } from '../Code'
import { siteAddresses } from '../console'
import { endpoints, sessionExample, sessionFields, sessionStatuses } from '../reference'

export function Sessions() {
  const { api } = siteAddresses()

  return (
    <article>
      <h1>Checkout sessions</h1>
      <p>
        A checkout session is the payment of one order that a member can approve for 15 minutes. Both endpoints answer at <code>{api}</code>, take the key
        as <code>Authorization: Bearer &lt;key&gt;</code> and need the scope <code>CHECKOUT</code>.
      </p>

      {endpoints.map((endpoint) => (
        <section key={endpoint.path}>
          <h2>
            <code>
              {endpoint.method} {endpoint.path}
            </code>
          </h2>
          <p>{endpoint.what}</p>
          {endpoint.request.length > 0 ? <Fields caption="The request body, as JSON" fields={endpoint.request} /> : <p>It takes no body.</p>}
        </section>
      ))}

      <h2>The session</h2>
      <p>Both endpoints answer the session.</p>
      <Fields caption="The fields of a session" fields={sessionFields} />
      <Code label="A session">{JSON.stringify(sessionExample, null, 2)}</Code>
      <p>
        A later release can add a field. Ignore a field you do not know, and do not refuse an answer for it.
      </p>

      <h2>Status</h2>
      <table>
        <caption>The status of a session</caption>
        <thead>
          <tr>
            <th scope="col">Status</th>
            <th scope="col">What it means, and what the shop does</th>
          </tr>
        </thead>
        <tbody>
          {sessionStatuses.map((status) => (
            <tr key={status.name}>
              <td>
                <code>{status.name}</code>
              </td>
              <td>{status.what}</td>
            </tr>
          ))}
        </tbody>
      </table>
      <p>
        Only <code>PAID</code> completes an order. A session that is <code>PAID</code>, <code>FAILED</code> or <code>EXPIRED</code> does not change again.
      </p>
    </article>
  )
}
