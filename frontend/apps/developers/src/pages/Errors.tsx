import { errors, merchantLimitPerMinute } from '../reference'

export function Errors() {
  return (
    <article>
      <h1>Errors</h1>
      <p>
        An error answers JSON with <code>error</code>, a code that does not change, and <code>message</code>, a sentence for a person. Decide by the code
        and the HTTP status, never by the message.
      </p>
      <table>
        <caption>The errors of the checkout sessions</caption>
        <thead>
          <tr>
            <th scope="col">Code</th>
            <th scope="col">Status</th>
            <th scope="col">When</th>
            <th scope="col">What to do</th>
          </tr>
        </thead>
        <tbody>
          {errors.map((error) => (
            <tr key={error.code}>
              <td>
                <code>{error.code}</code>
              </td>
              <td>{error.status}</td>
              <td>{error.when}</td>
              <td>{error.then}</td>
            </tr>
          ))}
        </tbody>
      </table>

      <h2>Without a code</h2>
      <ul>
        <li>
          429: more than {merchantLimitPerMinute} requests a minute came from one address. Wait and send the request again.
        </li>
        <li>
          500 and above, or no answer: JayPay did not say what happened. Opening a session again with the same <code>orderId</code> and{' '}
          <code>amount</code> is safe, because it answers the same session.
        </li>
      </ul>

      <h2>Never put the key into an error</h2>
      <p>JayPay puts no key into an answer or a log. Do the same in your server: log the code and the status, not the request headers.</p>
    </article>
  )
}
