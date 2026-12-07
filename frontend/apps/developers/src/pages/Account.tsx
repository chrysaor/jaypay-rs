import { siteAddresses } from '../console'

const screens = [
  { name: 'Open API keys', path: '/api-keys', what: 'Create a key, see it once, list the keys by their first characters, revoke one, and read who changed them.' },
  { name: 'Open payments', path: '/payments', what: 'The payments of your shop, with their status and their fee.' },
  { name: 'Open refunds', path: '/refunds', what: 'Ask for a refund and follow it.' },
  { name: 'Open webhooks', path: '/webhooks', what: 'Register an endpoint, see its signing secret once, rotate it, and send a delivery again.' },
  { name: 'Open the statement', path: '/statement', what: 'Sales, fees and refunds of a period.' },
]

export function Account() {
  const { console: merchantConsole } = siteAddresses()

  return (
    <article>
      <h1>Your keys and payments</h1>
      <p>
        Keys and payments belong to a merchant, so they are behind the sign-in of the merchant, in the merchant console of the JayPay site. This site holds
        no sign-in, no key and no payment: it only explains.
      </p>
      <ul className="links">
        {screens.map((screen) => (
          <li key={screen.path}>
            <a href={`${merchantConsole}${screen.path}`}>{screen.name}</a>
            <div>{screen.what}</div>
          </li>
        ))}
      </ul>
    </article>
  )
}
