import { Card } from '@jaypay/ui/Card'
import { CursorPager } from '@jaypay/ui/CursorPager'
import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { formatDateTime, formatWon } from '@jaypay/ui/format'
import { QueuePager } from '@jaypay/ui/QueuePager'
import { useQueueMark } from '@jaypay/ui/queueMark'
import { StatusBadge } from '@jaypay/ui/StatusBadge'
import { useMarkTrail } from '@jaypay/ui/trail'
import { useQuery } from '@tanstack/react-query'
import { Link, useSearchParams } from 'react-router'
import {
  findBatch,
  findBatches,
  findBatchPayments,
  findMerchantWaits,
  findSettlements,
  type MerchantWait,
} from '../api/payoutBatches'
import { payoutLimitPage } from '../settlementSite'
import { CancelAtTheBank, Holds, PayoutHoldRelease } from './PayoutHoldRelease'
import { PayoutRecheck, Rechecks } from './PayoutRecheck'
import { limitReasons, paymentStateOf, reasonOf, stageOf, stepsOf, troubleOf, troubleOfWait, type Settlement, type Trouble } from './payoutBatchSteps'

const readEvery = 15_000

function withParams(params: URLSearchParams, changes: Record<string, string | null>) {
  const next = new URLSearchParams(params)
  for (const [name, value] of Object.entries(changes)) {
    next.delete(name)
    if (value !== null) next.set(name, value)
  }
  return `?${next.toString()}`
}

function useSettlements(batchIds: string[]) {
  const settlements = useQuery({
    queryKey: ['payout-batches', 'settlements', batchIds],
    queryFn: () => findSettlements(batchIds),
    enabled: batchIds.length > 0,
    refetchInterval: readEvery,
  })
  const rows = settlements.data
  return {
    error: settlements.error,
    of: (batchId: string): Settlement =>
      rows === undefined || settlements.error ? { read: false } : { read: true, row: rows.find((row) => row.batchId === batchId) ?? null },
    reading: settlements.isPending && batchIds.length > 0,
  }
}

function TroubleBox({ trouble }: { trouble: Trouble }) {
  return (
    <div className={`notice ${trouble.tone === 'danger' ? 'notice-error' : 'notice-info'}`} role="note" aria-label="What keeps this payout">
      <strong>{trouble.title}</strong>
      <p>{trouble.why}</p>
      <p>Since {formatDateTime(trouble.since)}.</p>
      {trouble.checks.length > 0 ? (
        <ul>
          {trouble.checks.map(({ said, holds }) => (
            <li key={said}>
              {said}: {holds ? 'yes' : 'not yet'}
            </li>
          ))}
        </ul>
      ) : null}
      <p>
        <strong>What to do:</strong> {trouble.todo}
      </p>
    </div>
  )
}

function BatchPayments({ batchId }: { batchId: string }) {
  const mark = useQueueMark('paymentsAfter')
  const listed = useQuery({
    queryKey: ['payout-batches', 'payments', batchId, mark.after],
    queryFn: () => findBatchPayments(batchId, mark.after),
    refetchInterval: readEvery,
  })
  const payments = listed.data?.payments ?? []
  return (
    <section aria-label="Payments of this batch">
      <h3>Payments of this batch</h3>
      <ErrorNotice error={listed.error} />
      {listed.data && payments.length === 0 ? <p className="empty">No payment is in the batch yet.</p> : null}
      {payments.length > 0 ? (
        <div className="table-scroll">
          <table>
            <thead>
              <tr>
                <th>Payment</th>
                <th>Sent</th>
                <th>State</th>
              </tr>
            </thead>
            <tbody>
              {payments.map((payment) => {
                const { label, tone } = paymentStateOf(payment.state)
                return (
                  <tr key={payment.paymentId}>
                    <td>{payment.paymentId}</td>
                    <td>{formatWon(payment.sent)}</td>
                    <td>
                      <StatusBadge tone={tone}>{label}</StatusBadge>
                    </td>
                  </tr>
                )
              })}
            </tbody>
          </table>
        </div>
      ) : null}
      <QueuePager mark={mark} nextAfter={listed.data?.nextAfter} busy={listed.isFetching} label="Pages of the payments of this batch" />
    </section>
  )
}

function BatchCard({ batchId }: { batchId: string }) {
  const [params] = useSearchParams()
  const detail = useQuery({ queryKey: ['payout-batches', 'batch', batchId], queryFn: () => findBatch(batchId), refetchInterval: readEvery })
  const settlements = useSettlements([batchId])
  const shown = detail.data
  if (shown === undefined) {
    return (
      <Card title="Payout batch">
        <ErrorNotice error={detail.error} />
        {detail.error ? null : <p className="muted">Reading the batch…</p>}
      </Card>
    )
  }
  const { batch } = shown
  const settlement = settlements.of(batchId)
  const trouble = troubleOf(shown)
  const open = params.get('payments') === 'shown'
  return (
    <Card title={`Merchant ${batch.merchantId}`}>
      <ErrorNotice error={detail.error} />
      {trouble === null ? null : <TroubleBox trouble={trouble} />}
      <PayoutRecheck batch={batch} />
      <PayoutHoldRelease batchId={batchId} release={shown.release} />
      <CancelAtTheBank batch={batch} />
      <p className="amount">{formatWon(batch.amount)}</p>
      <p className="muted">
        {`${batch.payments.toLocaleString('en-US')} payment${batch.payments === 1 ? '' : 's'}, payout day ${batch.payoutDay}`}
      </p>
      <ol className="timeline" aria-label="Steps of this batch">
        {stepsOf(shown, settlement).map(({ title, state, note, bar }) => (
          <li key={title} className={`step step-${state}`} aria-current={state === 'now' ? 'step' : undefined}>
            <strong>{title}</strong>
            {bar === null ? null : <progress className="step-bar" aria-label={title} value={bar.done} max={Math.max(bar.of, 1)} />}
            <div className="step-meta">
              {title === 'Settle the payments' && settlements.reading ? 'Reading…' : note}
            </div>
          </li>
        ))}
      </ol>
      <dl className="facts">
        <dt>Merchant</dt>
        <dd>
          <Link to={`/members/${encodeURIComponent(batch.merchantId)}`}>{batch.merchantId}</Link>
        </dd>
        <dt>Batch</dt>
        <dd className="batch-id">{batch.batchId}</dd>
      </dl>
      <Holds batchId={batchId} />
      <Rechecks batchId={batchId} />
      <p>
        <Link to={withParams(params, { payments: open ? null : 'shown', paymentsAfter: null })}>
          {open ? 'Hide the payments of this batch' : 'See the payments of this batch'}
        </Link>
      </p>
      {open ? <BatchPayments batchId={batchId} /> : null}
    </Card>
  )
}

function PayoutLimitLink({ wait: { merchantId, reason } }: { wait: MerchantWait }) {
  if (!limitReasons.includes(reason)) return null
  return (
    <a href={payoutLimitPage(merchantId)} aria-label={`Payout limit of merchant ${merchantId}`}>
      Payout limit
    </a>
  )
}

function WaitCard({ merchantId, wait, read }: { merchantId: string; wait: MerchantWait | undefined; read: boolean }) {
  const [params] = useSearchParams()
  return (
    <Card title={`Merchant ${merchantId}`}>
      {wait === undefined ? (
        <p className="muted">{read ? 'This merchant is not on this page of the merchants that wait.' : 'What this merchant waits for is not known.'}</p>
      ) : (
        <>
          <TroubleBox trouble={troubleOfWait(wait)} />
          <p className="amount">{formatWon(wait.amount)}</p>
          <p className="muted">There is no batch yet. The last run looked {formatDateTime(wait.notedAt)}.</p>
          <PayoutLimitLink wait={wait} />
          {wait.waitsFor === null ? null : (
            <p>
              <Link to={withParams(params, { merchant: null, batch: wait.waitsFor, payments: null, paymentsAfter: null, rechecks: null, holds: null })}>
                {wait.stuck ? 'See the earlier batch' : 'See the batch'}
              </Link>
            </p>
          )}
        </>
      )}
      <p>
        <Link to={`/members/${encodeURIComponent(merchantId)}`}>Open the merchant</Link>
      </p>
    </Card>
  )
}

const columns = ['Merchant', 'Payout day', 'Payments', 'Amount', 'Step now', 'Since'] as const
const onlyWide: readonly string[] = ['Payout day', 'Payments']

function Head() {
  return (
    <thead>
      <tr>
        {columns.map((column) => (
          <th key={column} className={onlyWide.includes(column) ? 'only-wide' : undefined}>
            {column}
          </th>
        ))}
      </tr>
    </thead>
  )
}

export function PayoutBatches() {
  const [params, setParams] = useSearchParams()
  const stuck = params.get('show') === 'stuck'
  const batchId = params.get('batch')
  const merchantId = params.get('merchant')
  const trail = useMarkTrail('batches')
  const mark = useQueueMark('waitsAfter')
  const batches = useQuery({
    queryKey: ['payout-batches', 'batches', stuck, trail.before],
    queryFn: () => findBatches(stuck, trail.before),
    refetchInterval: readEvery,
  })
  const waits = useQuery({
    queryKey: ['payout-batches', 'waits', stuck, mark.after],
    queryFn: () => findMerchantWaits(stuck, mark.after),
    refetchInterval: readEvery,
  })
  const listed = batches.data?.batches ?? []
  const waiting = waits.data?.waits ?? []
  const settlements = useSettlements(listed.map((batch) => batch.batchId))
  const choose = (changes: Record<string, string | null>) =>
    withParams(params, { batch: null, merchant: null, payments: null, paymentsAfter: null, rechecks: null, holds: null, ...changes })
  const show = (only: 'stuck' | null) => {
    setParams(only === null ? {} : { show: only })
  }
  return (
    <>
      <h1>Payout batches</h1>
      <p className="summary">
        How far the one transfer a day to each merchant is, and why and since when it waits. The page reads again every 15 seconds.
      </p>
      <div className="toolbar" role="group" aria-label="Which payouts are shown">
        <button type="button" aria-pressed={!stuck} onClick={() => { show(null) }}>
          All payouts
        </button>
        <button type="button" aria-pressed={stuck} onClick={() => { show('stuck') }}>
          Stuck only
        </button>
      </div>
      <div className="flow-layout">
        <div>
          <section aria-label="Merchants that wait without a batch">
            <h2>Merchants that wait without a batch</h2>
            <ErrorNotice error={waits.error} />
            {waits.error ? <p className="summary">payment-service could not be read, so it is not known which merchants wait.</p> : null}
            {waits.data && waiting.length === 0 ? (
              <p className="empty">
                No merchant waits here. While all payouts are stopped no merchant is listed: see the Payout stop page of the settlement site.
              </p>
            ) : null}
            {waiting.length > 0 ? (
              <div className="flow-list">
                <table>
                  <Head />
                  <tbody>
                    {waiting.map((wait) => {
                      const { label, tone } = reasonOf(wait.reason)
                      return (
                        <tr key={wait.merchantId} aria-current={wait.merchantId === merchantId ? 'true' : undefined}>
                          <td>
                            <Link to={choose({ merchant: wait.merchantId })}>{wait.merchantId}</Link>
                          </td>
                          <td className="only-wide">–</td>
                          <td className="only-wide">–</td>
                          <td>{formatWon(wait.amount)}</td>
                          <td>
                            <StatusBadge tone={tone}>{label}</StatusBadge> <PayoutLimitLink wait={wait} />
                          </td>
                          <td>{formatDateTime(wait.since)}</td>
                        </tr>
                      )
                    })}
                  </tbody>
                </table>
              </div>
            ) : null}
            <QueuePager mark={mark} nextAfter={waits.data?.nextAfter} busy={waits.isFetching} label="Pages of the merchants that wait" />
          </section>
          <section aria-label="Batches" className="batches">
            <h2>Batches</h2>
            <ErrorNotice error={batches.error} />
            {batches.error ? <p className="summary">money-service could not be read, so nothing is known about the batches.</p> : null}
            {settlements.error ? (
              <p className="notice notice-info">
                How far the settlement is could not be read: payment-service did not answer. The steps before it are shown.
              </p>
            ) : null}
            {batches.data && listed.length === 0 ? (
              <p className="empty">{stuck ? 'No batch is stuck.' : trail.page > 1 ? 'No batch is left on this page.' : 'No batch has been made yet.'}</p>
            ) : null}
            {listed.length > 0 ? (
              <div className="flow-list">
                <table>
                  <Head />
                  <tbody>
                    {listed.map((batch) => {
                      const { label, tone, since } = stageOf(batch, settlements.of(batch.batchId))
                      return (
                        <tr key={batch.batchId} aria-current={batch.batchId === batchId ? 'true' : undefined}>
                          <td>
                            <Link to={choose({ batch: batch.batchId })}>{batch.merchantId}</Link>
                          </td>
                          <td className="only-wide">{batch.payoutDay}</td>
                          <td className="only-wide">{batch.payments.toLocaleString('en-US')}</td>
                          <td>{formatWon(batch.amount)}</td>
                          <td>
                            <StatusBadge tone={tone}>{label}</StatusBadge>
                          </td>
                          <td>{formatDateTime(since)}</td>
                        </tr>
                      )
                    })}
                  </tbody>
                </table>
              </div>
            ) : null}
            <CursorPager trail={trail} nextBefore={batches.data?.nextAfter} busy={batches.isFetching} label="Pages of the batches" />
          </section>
        </div>
        {batchId !== null ? (
          <BatchCard key={batchId} batchId={batchId} />
        ) : merchantId !== null ? (
          <WaitCard merchantId={merchantId} wait={waiting.find((wait) => wait.merchantId === merchantId)} read={waits.data !== undefined} />
        ) : (
          <p className="empty">Choose a merchant to see its steps.</p>
        )}
      </div>
    </>
  )
}
