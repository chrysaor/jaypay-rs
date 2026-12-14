import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { formatDateTime } from '@jaypay/ui/format'
import { CursorPager } from '@jaypay/ui/CursorPager'
import { useTrail } from '@jaypay/ui/trail'
import { keepPreviousData, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { findFailedDeliveries, resendDelivery, type Delivery } from '../api/webhook'
import { EvidenceForm } from '../EvidenceForm'
import { exportPaths } from '../api/export'
import { ExportMenu } from '../ExportMenu'
import { useAccess, useMemberId } from '../permissions'

function Resend({ delivery }: { delivery: Delivery }) {
  const queryClient = useQueryClient()
  const resend = useMutation({
    mutationFn: resendDelivery,
    onSettled: () => {
      void queryClient.invalidateQueries({ queryKey: ['webhook-deliveries'] })
    },
  })
  return (
    <div className="stack">
      <EvidenceForm
        subject={`delivery ${String(delivery.deliveryId)}`}
        buttons={[{ key: 'resend', label: 'Send again' }]}
        pending={resend.isPending}
        onAct={(_, evidence) => {
          resend.mutate({ ...evidence, deliveryId: delivery.deliveryId })
        }}
      />
      {resend.data ? (
        <p className="notice notice-success" role="status">
          Delivery {resend.data.deliveryId} is {resend.data.deliveryStatus}.
        </p>
      ) : null}
      <ErrorNotice error={resend.error} />
    </div>
  )
}

export function WebhookDeliveries() {
  const { acts } = useAccess()
  const memberId = useMemberId()
  const trail = useTrail()
  const deliveries = useQuery({
    queryKey: ['webhook-deliveries', trail.before],
    queryFn: () => findFailedDeliveries(trail.before),
    placeholderData: keepPreviousData,
  })
  const rows = deliveries.data?.deliveries ?? []
  return (
    <>
      <h1>Webhook deliveries</h1>
      <p className="summary">
        The webhooks to merchants that failed after every attempt, newest first and fifty a page. A settlement manager sends one again with a reason
        once the merchant fixed its endpoint, and the delivery starts its attempts over.
      </p>
      <ExportMenu what="the failed deliveries" path={exportPaths.webhookDeliveries} />
      <ErrorNotice error={deliveries.error} />
      {deliveries.data?.deliveries.length === 0 ? <p className="empty">No delivery failed.</p> : null}
      {rows.length > 0 ? (
        <table>
          <thead>
            <tr>
              <th>Delivery</th>
              <th>Merchant</th>
              <th>Endpoint</th>
              <th>Attempts</th>
              <th>Last answer</th>
              <th>Failed at</th>
              {acts ? <th>Delivery action</th> : null}
            </tr>
          </thead>
          <tbody>
            {rows.map((delivery) => (
              <tr key={delivery.deliveryId}>
                <td>
                  #{delivery.deliveryId} {delivery.eventType} of refund #{delivery.refundId}
                </td>
                <td>{memberId(delivery.merchantId)}</td>
                <td>{delivery.url}</td>
                <td>{delivery.attempts}</td>
                <td>{delivery.lastStatusCode === null ? (delivery.lastError ?? 'None') : String(delivery.lastStatusCode)}</td>
                <td>{delivery.failedAt === null ? 'Not failed' : formatDateTime(delivery.failedAt)}</td>
                {acts ? (
                  <td>
                    <Resend delivery={delivery} />
                  </td>
                ) : null}
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
      <CursorPager trail={trail} nextBefore={deliveries.data?.nextBefore} busy={deliveries.isFetching} />
    </>
  )
}
