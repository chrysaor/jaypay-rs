import { useState } from 'react'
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
  const [reasonCode, setReasonCode] = useState<ReasonCode>('SYSTEM_FAULT')
  const [reason, setReason] = useState('')
  const [reference, setReference] = useState('')
  return (
    <div className="stack">
      <label>
        Reason code for {subject}
        <select
          value={reasonCode}
          onChange={(event) => {
            setReasonCode(event.target.value as ReasonCode)
          }}
        >
          {Object.entries(reasonCodes).map(([code, label]) => (
            <option key={code} value={code}>
              {label}
            </option>
          ))}
        </select>
      </label>
      <label>
        Reason for {subject}
        <input
          value={reason}
          maxLength={1000}
          onChange={(event) => {
            setReason(event.target.value)
          }}
        />
      </label>
      <label>
        Reference for {subject}
        <input
          value={reference}
          maxLength={200}
          onChange={(event) => {
            setReference(event.target.value)
          }}
        />
      </label>
      <div className="toolbar">
        {buttons.map((button) => (
          <button
            key={button.key}
            type="button"
            disabled={pending || reason.trim() === '' || (button.needsReference === true && reference.trim() === '')}
            onClick={() => {
              onAct(button.key, { reasonCode, reason: reason.trim(), reference: reference.trim() })
              setReason('')
              setReference('')
            }}
          >
            {button.label}
          </button>
        ))}
      </div>
    </div>
  )
}
