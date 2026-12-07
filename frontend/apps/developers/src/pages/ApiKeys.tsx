import { Fields } from '../Code'
import { siteAddresses } from '../console'
import { apiKeyFields, scopes } from '../reference'

export function ApiKeys() {
  const keys = `${siteAddresses().console}/api-keys`

  return (
    <article>
      <h1>API keys</h1>
      <p>
        A key proves that a request comes from the server of a merchant. The merchant creates, replaces and revokes its keys on the{' '}
        <a href={keys}>API keys screen of the merchant console</a>, signed in as the merchant.
      </p>

      <h2>A key is shown once</h2>
      <p>
        The key is <code>jp_</code> and 64 hex digits. The screen shows it once, right after it was created, and JayPay stores only its hash, so nobody,
        not the merchant and not JayPay, can read it again. A key that was lost is replaced, not recovered. Lists, logs and records name a key by its id
        and its first 11 characters.
      </p>
      <p className="note">
        Keep the key in the environment of your server. It does not belong in the code of a page, in a variable a bundler puts into a page, in a repository
        or in a log.
      </p>

      <h2>Scopes</h2>
      <table>
        <caption>What a key may do</caption>
        <thead>
          <tr>
            <th scope="col">Scope</th>
            <th scope="col">What it opens</th>
          </tr>
        </thead>
        <tbody>
          {scopes.map((scope) => (
            <tr key={scope.name}>
              <td>
                <code>{scope.name}</code>
              </td>
              <td>{scope.what}</td>
            </tr>
          ))}
        </tbody>
      </table>
      <p>
        Give a key only the scopes its server needs. A request with a key that lacks the scope answers 403 <code>API_KEY_SCOPE_MISSING</code>.
      </p>

      <h2>Replace a key without a gap</h2>
      <p>A merchant holds any number of keys, and each works until it is revoked. So a key is replaced while the shop keeps taking payments:</p>
      <ol>
        <li>Create a second key with the same scopes.</li>
        <li>Give the second key to your server and restart it, or deploy it.</li>
        <li>Check that a new order opens a checkout session.</li>
        <li>Revoke the first key.</li>
      </ol>
      <p>Between the first and the last step both keys work, and a session one key opened is read by the other.</p>

      <h2>Revoke a key</h2>
      <p>
        A revoked key is refused from the next request on, with 401 <code>INVALID_API_KEY</code>. Revoke a key at once when it may have leaked, then
        create another. Revoking cannot be undone.
      </p>

      <h2>Who changed a key</h2>
      <p>
        Every creation and every revocation is recorded with the key id, who did it and when, and the record cannot be changed. The merchant reads it under
        Changes of the keys on the same screen. JayPay staff see the list of keys without the keys, and can revoke one with a reason, which the record
        keeps. Staff cannot create a key and never see one.
      </p>

      <h2>A key in a list</h2>
      <Fields caption="The fields of a key as the console lists it" fields={apiKeyFields} />
    </article>
  )
}
