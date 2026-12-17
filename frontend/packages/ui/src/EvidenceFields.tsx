import type { EvidenceState } from './evidence'

export function EvidenceFields<Code extends string>({
  subject,
  codes,
  evidence,
  referenceLabel = 'Reference',
}: {
  subject: string
  codes: Record<Code, string>
  evidence: EvidenceState<Code>
  referenceLabel?: 'Reference' | 'Evidence'
}) {
  return (
    <>
      <label>
        Reason code for {subject}
        <select
          value={evidence.reasonCode}
          onChange={(event) => {
            evidence.setReasonCode(event.target.value as Code)
          }}
        >
          {(Object.entries(codes) as [Code, string][]).map(([code, label]) => (
            <option key={code} value={code}>
              {label}
            </option>
          ))}
        </select>
      </label>
      <label>
        Reason for {subject}
        <input
          value={evidence.reason}
          maxLength={1000}
          onChange={(event) => {
            evidence.setReason(event.target.value)
          }}
        />
      </label>
      <label>
        {referenceLabel} for {subject}
        <input
          value={evidence.reference}
          maxLength={200}
          onChange={(event) => {
            evidence.setReference(event.target.value)
          }}
        />
      </label>
    </>
  )
}
