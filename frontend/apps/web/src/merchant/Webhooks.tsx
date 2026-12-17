import { StatusBadge } from '@jaypay/ui/StatusBadge'
import { Card } from '@jaypay/ui/Card'
import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { readForm } from '@jaypay/ui/form'
import { formatDateTime } from '@jaypay/ui/format'
import { CursorPager } from '@jaypay/ui/CursorPager'
import { useTrail } from '@jaypay/ui/trail'
import { keepPreviousData, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useState } from 'react'
import { addEndpoint, disableEndpoint, findDeliveries, findEndpoints, resendDelivery, rotateSigningSecret, type Change } from '../api/merchant'
import { useMerchant } from './useMerchant'

const reasonCodes = [
  { value: 'CUSTOMER_REQUEST', label: 'We asked for it' },
  { value: 'SYSTEM_FAULT', label: 'Our system had a fault' },
  { value: 'OTHER', label: 'Other' },
]

function ReasonFields() {
  return (
    <>
      <label>
        Reason code
        <select name="reasonCode" defaultValue="CUSTOMER_REQUEST">
          {reasonCodes.map((code) => (
            <option key={code.value} value={code.value}>
              {code.label}
            </option>
          ))}
        </select>
      </label>
      <label>
        Reason
        <input name="reason" maxLength={1000} required />
      </label>
    </>
  )
}

function changeOf(form: ReturnType<typeof readForm>): Change {
  return { reasonCode: form.text('reasonCode'), reason: form.text('reason') }
}

type Shown = { endpointId: number; url: string; signingSecret: string }

export function Webhooks() {
  const merchantId = useMerchant()
  const queryClient = useQueryClient()
  const [shown, setShown] = useState<Shown | null>(null)
  const [acting, setActing] = useState<{ endpointId: number; action: 'disable' | 'rotate' } | null>(null)
  const endpoints = useQuery({ queryKey: ['webhook-endpoints', merchantId], queryFn: () => findEndpoints(merchantId) })
  const trail = useTrail()
  const deliveries = useQuery({
    queryKey: ['webhook-deliveries', merchantId, trail.before],
    queryFn: () => findDeliveries(merchantId, { before: trail.before }),
    placeholderData: keepPreviousData,
  })
  const refresh = () => {
    void queryClient.invalidateQueries({ queryKey: ['webhook-endpoints', merchantId] })
    void queryClient.invalidateQueries({ queryKey: ['webhook-deliveries', merchantId] })
  }
  const add = useMutation({
    mutationFn: ({ url, change }: { url: string; change: Change }) => addEndpoint(merchantId, url, change),
    onSuccess: (added) => {
      setShown(added)
      refresh()
    },
  })
  const act = useMutation({
    mutationFn: async ({ endpointId, action, change }: { endpointId: number; action: 'disable' | 'rotate'; change: Change }) =>
      action === 'rotate' ? rotateSigningSecret(merchantId, endpointId, change) : { ...(await disableEndpoint(merchantId, endpointId, change)), signingSecret: null },
    onSuccess: (changed) => {
      setActing(null)
      setShown(changed.signingSecret === null ? null : { ...changed, signingSecret: changed.signingSecret })
      refresh()
    },
  })
  const resend = useMutation({
    mutationFn: (deliveryId: number) => resendDelivery(merchantId, deliveryId, { reasonCode: 'CUSTOMER_REQUEST', reason: 'Resent from the merchant console' }),
    onSuccess: refresh,
  })
  return (
    <>
      {shown ? (
        <Card title="Signing secret">
          <p role="alert" className="notice notice-warn">
            Copy the signing secret of {shown.url} now. JayPay shows it only this once and cannot show it again. If you lose it, rotate the secret.
          </p>
          <code className="secret">{shown.signingSecret}</code>
          <button type="button" onClick={() => { setShown(null); }}>
            I copied it
          </button>
        </Card>
      ) : null}
      <Card title="Add a webhook endpoint">
        <form
          className="stack"
          onSubmit={(event) => {
            const form = readForm(event)
            add.mutate({ url: form.text('url'), change: changeOf(form) })
          }}
        >
          <label>
            URL
            <input name="url" type="url" placeholder="https://" required />
          </label>
          <ReasonFields />
          <button className="primary" disabled={add.isPending}>
            Add endpoint
          </button>
        </form>
        <ErrorNotice error={add.error} />
      </Card>
      <Card title="Webhook endpoints">
        <ErrorNotice error={endpoints.error ?? act.error} />
        {endpoints.data?.endpoints.length === 0 ? <p className="muted">No endpoints yet.</p> : null}
        {endpoints.data ? (
          <ul className="list">
            {endpoints.data.endpoints.map((endpoint) => (
              <li key={endpoint.endpointId}>
                <p>
                  {endpoint.url} <StatusBadge>{endpoint.endpointStatus}</StatusBadge>
                </p>
                <p className="muted">
                  Added {formatDateTime(endpoint.createdAt)}
                  {endpoint.previousSigningSecretValidUntil ? `, the previous secret is valid until ${formatDateTime(endpoint.previousSigningSecretValidUntil)}` : ''}
                </p>
                {endpoint.endpointStatus === 'ENABLED' ? (
                  <div className="pager">
                    <button type="button" onClick={() => { setActing({ endpointId: endpoint.endpointId, action: 'rotate' }); }}>
                      Rotate secret
                    </button>
                    <button type="button" onClick={() => { setActing({ endpointId: endpoint.endpointId, action: 'disable' }); }}>
                      Switch off
                    </button>
                  </div>
                ) : null}
                {acting?.endpointId === endpoint.endpointId ? (
                  <form
                    className="stack"
                    aria-label={acting.action === 'rotate' ? 'Rotate the secret' : 'Switch the endpoint off'}
                    onSubmit={(event) => {
                      const form = readForm(event)
                      act.mutate({ ...acting, change: changeOf(form) })
                    }}
                  >
                    <ReasonFields />
                    <button className="primary" disabled={act.isPending}>
                      {acting.action === 'rotate' ? 'Rotate the secret' : 'Switch off'}
                    </button>
                  </form>
                ) : null}
              </li>
            ))}
          </ul>
        ) : null}
      </Card>
      <Card title="Deliveries">
        <ErrorNotice error={deliveries.error ?? resend.error} />
        {deliveries.data ? (
          <table className="table">
            <thead>
              <tr>
                <th scope="col">Delivery</th>
                <th scope="col">Event</th>
                <th scope="col">URL</th>
                <th scope="col">Status</th>
                <th scope="col">Tries</th>
                <th scope="col">Last answer</th>
                <th scope="col" />
              </tr>
            </thead>
            <tbody>
              {deliveries.data.deliveries.map((delivery) => (
                <tr key={delivery.deliveryId}>
                  <th scope="row">{delivery.deliveryId}</th>
                  <td>
                    {delivery.eventType} of refund {delivery.refundId}
                  </td>
                  <td>{delivery.url}</td>
                  <td>{delivery.deliveryStatus}</td>
                  <td>{delivery.attempts}</td>
                  <td>{delivery.lastStatusCode ?? delivery.lastError ?? '-'}</td>
                  <td>
                    {delivery.deliveryStatus === 'PENDING' ? null : (
                      <button type="button" disabled={resend.isPending} onClick={() => { resend.mutate(delivery.deliveryId); }}>
                        Send again
                      </button>
                    )}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        ) : null}
        {deliveries.data?.deliveries.length === 0 ? <p className="muted">No deliveries yet.</p> : null}
        <CursorPager trail={trail} nextBefore={deliveries.data?.nextBefore} busy={deliveries.isFetching} />
      </Card>
    </>
  )
}
