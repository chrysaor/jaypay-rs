import { useSignOut, type Visit } from '../session'

const named = [
  ['iss', 'Issuer'],
  ['name', 'Name'],
  ['email', 'Email'],
  ['membership_id', 'Membership ID'],
] as const

function rowsOf(claims: Record<string, unknown>) {
  const namedClaims = new Set<string>(named.map(([claim]) => claim))
  const others = Object.keys(claims)
    .filter((claim) => !namedClaims.has(claim))
    .sort()
  return [
    ...named.map(([claim, label]) => ({ claim, label, value: claims[claim] })),
    ...others.map((claim) => ({ claim, label: null, value: claims[claim] })),
  ]
}

export function Claims({ visit }: { visit: Visit }) {
  const signOut = useSignOut(visit)
  return (
    <>
      <header className="topbar">
        <p className="brand">Partner test site</p>
        <button type="button" className="link-button" onClick={signOut}>
          Sign out
        </button>
      </header>
      <main className="content">
        <h1>Signed in over {visit.signIn.label}</h1>
        <p className="muted">{visit.signIn.route}</p>
        <div className="card">
          <table className="claims">
            <caption>Claims in the ID token</caption>
            <thead>
              <tr>
                <th scope="col">Claim</th>
                <th scope="col">Value</th>
              </tr>
            </thead>
            <tbody>
              {rowsOf(visit.claims).map(({ claim, label, value }) => (
                <tr key={claim}>
                  <th scope="row">
                    {label && `${label} `}
                    <code>{claim}</code>
                  </th>
                  <td>
                    {value === undefined ? (
                      <span className="muted">Not sent</span>
                    ) : typeof value === 'string' ? (
                      value
                    ) : (
                      JSON.stringify(value)
                    )}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </main>
    </>
  )
}
