import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { useTrail } from '@jaypay/ui/trail'
import { useState } from 'react'
import { useAccess } from '../permissions'
import { FindingAct, FindingHistory, type Refusal } from './FindingActions'
import type { Acted, Found, LedgerCheck } from './ledgerCheck'

export function useFindingDesk<F extends Found<A>, A extends Acted>(check: LedgerCheck<F, A>, onTheirRow: F[]) {
  const { editMembers } = useAccess()
  const [done, setDone] = useState('')
  const [refusals, setRefusals] = useState<Partial<Record<number, Refusal>>>({})
  const [historyOf, setHistoryOf] = useState<number | null>(null)
  const actionsTrail = useTrail('actionsTrail')
  const shown = new Set(onTheirRow.map((finding) => finding.findingId))
  const elsewhere = Object.entries(refusals).filter(([findingId]) => !shown.has(Number(findingId)))
  const history = ({ findingId }: F) =>
    historyOf === findingId ? (
      <FindingHistory check={check} findingId={findingId} />
    ) : (
      <button
        type="button"
        className="link-button"
        onClick={() => {
          if (actionsTrail.page > 1) actionsTrail.newest()
          setHistoryOf(findingId)
        }}
      >
        Show history
      </button>
    )
  const act = editMembers
    ? (finding: F) => (
        <FindingAct
          check={check}
          finding={finding}
          refusal={refusals[finding.findingId]}
          onSent={(findingId) => {
            setDone('')
            setRefusals((kept) => ({ ...kept, [findingId]: undefined }))
          }}
          onDone={setDone}
          onRefused={(findingId, refusal) => {
            setRefusals((kept) => ({ ...kept, [findingId]: refusal }))
          }}
        />
      )
    : undefined
  const notices = (
    <>
      {done === '' ? null : (
        <p className="notice notice-success" role="status">
          {done}
        </p>
      )}
      {elsewhere.map(([findingId, refusal]) =>
        refusal ? <ErrorNotice key={findingId} error={new Error(`Finding ${findingId} of ${refusal.subject}: ${refusal.error.message}`)} /> : null,
      )}
    </>
  )
  return { notices, history, act }
}
