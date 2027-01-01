import { ServerError } from '@jaypay/api/client'
import { ErrorNotice } from '@jaypay/ui/ErrorNotice'

function isNotThereYet(error: Error | null) {
  return error instanceof ServerError && error.status === 404 && error.code === null
}

export function ReadError({ error }: { error: Error | null }) {
  if (!isNotThereYet(error)) return <ErrorNotice error={error} />
  return (
    <p className="notice notice-info" role="status">
      The version that answered has no payout limits yet. An older version can still answer while a new one is rolled
      out. Read again when the rollout is over.
    </p>
  )
}
