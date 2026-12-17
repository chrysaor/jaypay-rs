import { useEvidence } from '@jaypay/ui/evidence'
import { EvidenceFields } from '@jaypay/ui/EvidenceFields'
import { reasonCodes, type Evidence, type ReasonCode } from './api/payout'

export type EvidenceButton = { key: string; label: string; needsReference?: boolean }

export function EvidenceForm({
  subject,
  buttons,
  pending,
  onAct,
}: {
  subject: string
  buttons: EvidenceButton[]
  pending: boolean
  onAct: (key: string, evidence: Evidence) => void
}) {
  const evidence = useEvidence<ReasonCode>('SYSTEM_FAULT')
  return (
    <div className="stack">
      <EvidenceFields subject={subject} codes={reasonCodes} evidence={evidence} />
      <div className="toolbar">
        {buttons.map((button) => (
          <button
            key={button.key}
            type="button"
            disabled={pending || !evidence.given || (button.needsReference === true && !evidence.referenced)}
            onClick={() => {
              onAct(button.key, evidence.taken())
              evidence.clear()
            }}
          >
            {button.label}
          </button>
        ))}
      </div>
    </div>
  )
}
