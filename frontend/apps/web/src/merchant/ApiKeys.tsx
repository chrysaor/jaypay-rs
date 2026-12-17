import { Card } from '@jaypay/ui/Card'
import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { formatDateTime } from '@jaypay/ui/format'
import { CursorPager } from '@jaypay/ui/CursorPager'
import { useTrail } from '@jaypay/ui/trail'
import { keepPreviousData, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { findKeyChanges, findKeys, issueKey, keyScopes, revokeKey } from '../api/merchant'
import { useMerchant } from './useMerchant'

const scopeText: Record<(typeof keyScopes)[number], string> = {
  CHECKOUT: 'Open checkout sessions',
  READ: 'Read payments, payouts and statements',
  REFUND: 'Ask for refunds',
  WEBHOOK: 'Manage webhook endpoints',
}

export function ApiKeys() {
  const merchantId = useMerchant()
  const queryClient = useQueryClient()
  const keysTrail = useTrail('keysTrail')
  const keys = useQuery({
    queryKey: ['api-keys', merchantId, keysTrail.before],
    queryFn: () => findKeys(merchantId, { before: keysTrail.before }),
    placeholderData: keepPreviousData,
  })
  const trail = useTrail()
  const changes = useQuery({
    queryKey: ['api-key-changes', merchantId, trail.before],
    queryFn: () => findKeyChanges(merchantId, { before: trail.before }),
    placeholderData: keepPreviousData,
  })
  const refresh = () => {
    void queryClient.invalidateQueries({ queryKey: ['api-keys', merchantId] })
    void queryClient.invalidateQueries({ queryKey: ['api-key-changes', merchantId] })
  }
  const issue = useMutation({ mutationFn: (scopes: string[]) => issueKey(merchantId, scopes), onSuccess: refresh })
  const revoke = useMutation({ mutationFn: (keyId: number) => revokeKey(merchantId, keyId), onSuccess: refresh })
  return (
    <>
      <Card title="Issue an API key">
        <form
          className="stack"
          onSubmit={(event) => {
            event.preventDefault()
            const data = new FormData(event.currentTarget)
            issue.mutate(keyScopes.filter((scope) => data.get(scope) === 'on'))
          }}
        >
          <fieldset>
            <legend>What the key may do</legend>
            {keyScopes.map((scope) => (
              <label key={scope} className="check">
                <input type="checkbox" name={scope} defaultChecked={scope !== 'WEBHOOK'} />
                {scopeText[scope]}
              </label>
            ))}
          </fieldset>
          <button className="primary" disabled={issue.isPending}>
            Issue key
          </button>
        </form>
        <ErrorNotice error={issue.error} />
        {issue.data ? (
          <div role="alert" className="notice notice-warn">
            <p>Copy the key now. JayPay shows it only this once and cannot show it again.</p>
            <code className="secret">{issue.data.key}</code>
          </div>
        ) : null}
      </Card>
      <Card title="API keys">
        <ErrorNotice error={keys.error ?? revoke.error} />
        {keys.data ? (
          <table className="table">
            <thead>
              <tr>
                <th scope="col">Key</th>
                <th scope="col">May</th>
                <th scope="col">Issued</th>
                <th scope="col">Revoked</th>
                <th scope="col" />
              </tr>
            </thead>
            <tbody>
              {keys.data.keys.map((key) => (
                <tr key={key.keyId}>
                  <th scope="row">{key.prefix}...</th>
                  <td>{key.scopes.join(', ')}</td>
                  <td>{formatDateTime(key.createdAt)}</td>
                  <td>{formatDateTime(key.revokedAt)}</td>
                  <td>
                    {key.revokedAt ? null : (
                      <button type="button" disabled={revoke.isPending} onClick={() => { revoke.mutate(key.keyId); }}>
                        Revoke {key.prefix}
                      </button>
                    )}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        ) : null}
        {keys.data?.keys.length === 0 ? (
          <p className="muted">{keysTrail.before === null ? 'No keys yet.' : 'No key is left on this page. Newer pages may still hold some.'}</p>
        ) : null}
        <CursorPager trail={keysTrail} nextBefore={keys.data?.nextBefore} busy={keys.isFetching} label="Pages of the keys" />
      </Card>
      <Card title="Changes of the keys">
        <ErrorNotice error={changes.error} />
        <ul className="list">
          {changes.data?.changes.map((change) => (
            <li key={change.changeId}>
              {formatDateTime(change.changedAt)}: {change.action} {change.prefix} by {change.changedBy.toLowerCase()}
            </li>
          ))}
        </ul>
        <CursorPager trail={trail} nextBefore={changes.data?.nextBefore} busy={changes.isFetching} label="Pages of the changes" />
      </Card>
    </>
  )
}
