import { useIsFetching, useQueryClient } from '@tanstack/react-query'
import { readServerAgain } from '../queryClient'
import { DirectTopUps } from './DirectTopUps'
import { PaidDespiteClose } from './PaidDespiteClose'
import { PaymentReviews } from './PaymentReviews'
import { PendingAccounts } from './PendingAccounts'
import { RemittanceReviews } from './RemittanceReviews'
import { TopUpReviews } from './TopUpReviews'
import { WaitingWork } from './WaitingWork'

export function Reviews() {
  const queryClient = useQueryClient()
  const fetching = useIsFetching()
  return (
    <>
      <div className="heading-row">
        <h1>Reviews</h1>
        <button
          type="button"
          onClick={() => {
            void readServerAgain(queryClient)
          }}
          disabled={fetching > 0}
        >
          Refresh
        </button>
      </div>
      <WaitingWork />
      <TopUpReviews />
      <DirectTopUps />
      <RemittanceReviews />
      <PaymentReviews />
      <PaidDespiteClose />
      <PendingAccounts />
    </>
  )
}
