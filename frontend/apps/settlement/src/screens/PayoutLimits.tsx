import { ServerError } from '@jaypay/api/client'
import { Card } from '@jaypay/ui/Card'
import { readForm } from '@jaypay/ui/form'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { Activity } from 'react'
import { useSearchParams } from 'react-router'
import { findPayoutLimit } from '../api/payoutLimit'
import { ChangeLimit } from '../payout-limits/ChangeLimit'
import { LimitChanges } from '../payout-limits/LimitChanges'
import { LimitFacts } from '../payout-limits/LimitFacts'
import { ReadError } from '../payout-limits/ReadError'
import { useAccess } from '../permissions'

const shown = { merchant: 'One merchant', changes: 'Recent changes' } as const

function LimitOfMerchant({ merchantId }: { merchantId: string }) {
  const { acts } = useAccess()
  const limit = useQuery({
    queryKey: ['payout-limits', 'merchant', merchantId],
    queryFn: () => findPayoutLimit(merchantId),
  })
  const noSuchMerchant = limit.error instanceof ServerError && limit.error.status < 500
  return (
    <>
      <ReadError error={limit.error} />
      {limit.data ? (
        <>
          <Card title={`Limit of merchant ${merchantId}`}>
            <LimitFacts limit={limit.data} />
          </Card>
          {acts ? (
            <ChangeLimit merchantId={merchantId} limit={limit.data} current={!limit.isFetching && !limit.isError} />
          ) : (
            <p className="summary">You can read this limit. Only a settlement manager changes it.</p>
          )}
        </>
      ) : null}
      {noSuchMerchant ? null : <LimitChanges merchantId={merchantId} label="Changes of this merchant" />}
    </>
  )
}

export function PayoutLimits() {
  const queryClient = useQueryClient()
  const [params, setParams] = useSearchParams()
  const merchantId = params.get('merchant') ?? ''
  const view = params.get('show') === 'changes' ? 'changes' : 'merchant'
  const show = (next: keyof typeof shown) => {
    setParams({ ...(merchantId === '' ? {} : { merchant: merchantId }), ...(next === 'changes' ? { show: next } : {}) })
  }
  return (
    <>
      <div className="heading-row">
        <h1>Payout limits</h1>
        <button
          type="button"
          onClick={() => {
            void queryClient.invalidateQueries({ queryKey: ['payout-limits'] })
          }}
        >
          Refresh
        </button>
      </div>
      <p className="summary">
        A merchant is paid by one batch a payout day, and a batch above the limit of the merchant waits whole. A settlement
        manager changes the limit of one merchant here, up to the most one person may set, and no payout is stopped for it.
        Each change is kept with who made it, when and why.
      </p>
      <nav className="tabs" aria-label="Payout limit views">
        {(Object.keys(shown) as (keyof typeof shown)[]).map((key) => (
          <button
            key={key}
            type="button"
            aria-current={key === view ? 'page' : undefined}
            onClick={() => {
              show(key)
            }}
          >
            {shown[key]}
          </button>
        ))}
      </nav>
      <Activity mode={view === 'merchant' ? 'visible' : 'hidden'}>
        <form
          className="toolbar"
          key={merchantId}
          onSubmit={(event) => {
            const merchant = readForm(event).text('merchant')
            setParams(merchant === '' ? {} : { merchant })
          }}
        >
          <label>
            Merchant id
            <input name="merchant" inputMode="numeric" maxLength={20} defaultValue={merchantId} />
          </label>
          <button type="submit">Find</button>
        </form>
        {merchantId === '' ? (
          <p className="empty">Enter the number of a merchant to see its limit.</p>
        ) : (
          <LimitOfMerchant key={`limit of ${merchantId}`} merchantId={merchantId} />
        )}
      </Activity>
      {view === 'changes' ? <LimitChanges merchantId={null} label="Recent changes of every merchant" /> : null}
    </>
  )
}
