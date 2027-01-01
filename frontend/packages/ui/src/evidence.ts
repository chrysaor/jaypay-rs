import { useState } from 'react'

export type Evidence<Code extends string> = { reasonCode: Code; reason: string; reference: string }

export type EvidenceState<Code extends string> = {
  reasonCode: Code
  reason: string
  reference: string
  given: boolean
  referenced: boolean
  setReasonCode: (code: Code) => void
  setReason: (reason: string) => void
  setReference: (reference: string) => void
  taken: () => Evidence<Code>
  clear: () => void
}

export function useEvidence<Code extends string>(first: Code, given?: Evidence<Code>): EvidenceState<Code> {
  const [reasonCode, setReasonCode] = useState<Code>(given?.reasonCode ?? first)
  const [reason, setReason] = useState(given?.reason ?? '')
  const [reference, setReference] = useState(given?.reference ?? '')
  return {
    reasonCode,
    reason,
    reference,
    given: reason.trim() !== '',
    referenced: reference.trim() !== '',
    setReasonCode,
    setReason,
    setReference,
    taken: () => ({ reasonCode, reason: reason.trim(), reference: reference.trim() }),
    clear: () => {
      setReason('')
      setReference('')
    },
  }
}
