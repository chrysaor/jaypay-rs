import { Card } from '@jaypay/ui/Card'
import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { readForm } from '@jaypay/ui/form'
import { formatWon } from '@jaypay/ui/format'
import { timeZone } from '@jaypay/ui/timeZone'
import { useMutation } from '@tanstack/react-query'
import { findStatement, type Statement } from '../api/merchant'
import { useMerchant } from './useMerchant'
import { lastDays, periodOf } from './period'
import { statementCsv, statementProblems } from './statement'

function download(statement: Statement, name: string) {
  const link = document.createElement('a')
  link.href = URL.createObjectURL(new Blob([statementCsv(statement)], { type: 'text/csv;charset=utf-8' }))
  link.download = name
  link.click()
  URL.revokeObjectURL(link.href)
}

export function StatementScreen() {
  const merchantId = useMerchant()
  const range = lastDays(31)
  const statement = useMutation({
    mutationFn: async ({ first, last }: { first: string; last: string }) => {
      const read = await findStatement(merchantId, periodOf(first, last))
      const problems = statementProblems(read)
      if (problems.length > 0) throw new Error(`The statement does not add up, so it is not downloaded. ${problems.join(' ')}`)
      download(read, `jaypay-statement-${merchantId}-${first}-${last}.csv`)
      return read
    },
  })
  return (
    <Card title="Statement">
      <p className="muted">
        A statement lists every sale and every refund of a period of at most 31 days, each with its fee, and ends with the totals the lines add up to. A
        sale is dated when it was asked and a refund when it succeeded. Days start at midnight in {timeZone()}, and the times in the file are in UTC.
      </p>
      <form
        className="inline-form"
        onSubmit={(event) => {
          const form = readForm(event)
          statement.mutate({ first: form.text('first'), last: form.text('last') })
        }}
      >
        <label>
          First day
          <input type="date" name="first" defaultValue={range.first} required />
        </label>
        <label>
          Last day
          <input type="date" name="last" defaultValue={range.last} required />
        </label>
        <button className="primary" disabled={statement.isPending}>
          Download CSV
        </button>
      </form>
      <ErrorNotice error={statement.error} />
      {statement.data ? (
        <dl className="details" aria-label="Downloaded statement">
          <dt>Lines</dt>
          <dd>{statement.data.lines.length}</dd>
          <dt>Sales</dt>
          <dd>{formatWon(statement.data.sales)}</dd>
          <dt>Fees</dt>
          <dd>{formatWon(statement.data.fees)}</dd>
          <dt>Refunds</dt>
          <dd>{formatWon(statement.data.refunds)}</dd>
          <dt>Fees back</dt>
          <dd>{formatWon(statement.data.feesBack)}</dd>
          <dt>Net</dt>
          <dd>{formatWon(statement.data.net)}</dd>
        </dl>
      ) : null}
    </Card>
  )
}
