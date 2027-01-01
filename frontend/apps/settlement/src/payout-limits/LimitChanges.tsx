import { CursorPager } from '@jaypay/ui/CursorPager'
import { formatDateTime, formatWon } from '@jaypay/ui/format'
import { useMarkTrail } from '@jaypay/ui/trail'
import { wordsOf } from '@jaypay/ui/words'
import { keepPreviousData, useQuery } from '@tanstack/react-query'
import { Link } from 'react-router'
import { reasonCodes } from '../api/payout'
import { findPayoutLimitChanges, type PayoutLimitChange } from '../api/payoutLimit'
import { useAccess, useMemberId } from '../permissions'
import { ReadError } from './ReadError'

function limitThen(change: PayoutLimitChange, own: number | null) {
  if (own !== null) return formatWon(own)
  return change.by === 'ONE_PERSON' ? `Default, ${formatWon(change.defaultThen)}` : 'Default'
}

function keyOf(change: PayoutLimitChange) {
  return change.by === 'ONE_PERSON' ? change.commandKey : change.requestKey
}

function MerchantOf({ merchantId }: { merchantId: string }) {
  const { seesMemberIds } = useAccess()
  const memberId = useMemberId()
  return seesMemberIds ? <Link to={`?${new URLSearchParams({ merchant: merchantId }).toString()}`}>{merchantId}</Link> : memberId(merchantId)
}

export function LimitChanges({ merchantId, label }: { merchantId: string | null; label: string }) {
  const trail = useMarkTrail(merchantId === null ? 'recent' : 'trail')
  const changes = useQuery({
    queryKey: ['payout-limits', 'changes', merchantId, trail.before],
    queryFn: () => findPayoutLimitChanges(merchantId, trail.before),
    placeholderData: keepPreviousData,
  })
  const rows = changes.data?.changes ?? []
  return (
    <section aria-label={label}>
      <h2>{label}</h2>
      <ReadError error={changes.error} />
      {changes.data && rows.length === 0 ? (
        <p className="empty">{trail.page > 1 ? 'No change is left on this page.' : 'No limit has been changed here.'}</p>
      ) : null}
      {rows.length > 0 ? (
        <div className="table-scroll">
          <table aria-label={label}>
            <thead>
              <tr>
                <th>Changed at</th>
                {merchantId === null ? <th>Merchant</th> : null}
                <th>Changed by</th>
                <th>From</th>
                <th>To</th>
                <th>Reason code</th>
                <th>Reason</th>
                <th>Reference</th>
                <th>Key</th>
              </tr>
            </thead>
            <tbody>
              {rows.map((change) => (
                <tr key={`${change.by} ${keyOf(change)}`}>
                  <td>{formatDateTime(change.changedAt)}</td>
                  {merchantId === null ? (
                    <td>
                      <MerchantOf merchantId={change.merchantId} />
                    </td>
                  ) : null}
                  <td>{change.by === 'ONE_PERSON' ? change.staff : `Asked by ${change.requestedBy}, approved by ${change.approvedBy}`}</td>
                  <td>{limitThen(change, change.ownBefore)}</td>
                  <td>{limitThen(change, change.ownAfter)}</td>
                  <td>{change.by === 'ONE_PERSON' ? wordsOf(reasonCodes, change.reasonCode) : '-'}</td>
                  <td className="evidence">{change.reason}</td>
                  <td>{change.reference ?? '-'}</td>
                  <td className="muted">{keyOf(change)}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      ) : null}
      <CursorPager trail={trail} nextBefore={changes.data?.nextBefore} busy={changes.isFetching} label={`Pages of: ${label}`} />
    </section>
  )
}
