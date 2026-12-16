import { render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import { useEvidence } from './evidence'
import { EvidenceFields } from './EvidenceFields'

const codes = { SYSTEM_FAULT: 'System fault', OTHER: 'Other' } as const
type Code = keyof typeof codes

function Form({ onAct, label }: { onAct: (evidence: unknown) => void; label?: 'Reference' | 'Evidence' }) {
  const evidence = useEvidence<Code>('SYSTEM_FAULT')
  return (
    <div>
      <EvidenceFields subject="r-1" codes={codes} evidence={evidence} referenceLabel={label} />
      <button
        type="button"
        disabled={!evidence.given}
        onClick={() => {
          onAct(evidence.taken())
          evidence.clear()
        }}
      >
        Act
      </button>
      <span data-testid="referenced">{String(evidence.referenced)}</span>
    </div>
  )
}

describe('EvidenceFields', () => {
  it('names each field after its subject and keeps the limits of the services', () => {
    render(<Form onAct={vi.fn()} />)

    expect(screen.getByLabelText('Reason code for r-1')).toHaveValue('SYSTEM_FAULT')
    expect(screen.getByLabelText('Reason for r-1')).toHaveAttribute('maxLength', '1000')
    expect(screen.getByLabelText('Reference for r-1')).toHaveAttribute('maxLength', '200')
    expect(screen.getAllByRole('option').map((option) => option.textContent)).toEqual(['System fault', 'Other'])
  })

  it('calls the reference evidence where a screen asks for evidence', () => {
    render(<Form onAct={vi.fn()} label="Evidence" />)

    expect(screen.getByLabelText('Evidence for r-1')).toHaveAttribute('maxLength', '200')
    expect(screen.queryByLabelText('Reference for r-1')).toBeNull()
  })

  it('gives the trimmed evidence once a reason is written and clears the texts after', async () => {
    const onAct = vi.fn()
    render(<Form onAct={onAct} />)
    expect(screen.getByRole('button', { name: 'Act' })).toBeDisabled()

    await userEvent.selectOptions(screen.getByLabelText('Reason code for r-1'), 'OTHER')
    await userEvent.type(screen.getByLabelText('Reason for r-1'), '  Checked  ')
    await userEvent.type(screen.getByLabelText('Reference for r-1'), ' #572 ')
    expect(screen.getByTestId('referenced')).toHaveTextContent('true')
    await userEvent.click(screen.getByRole('button', { name: 'Act' }))

    expect(onAct).toHaveBeenCalledWith({ reasonCode: 'OTHER', reason: 'Checked', reference: '#572' })
    expect(screen.getByLabelText('Reason for r-1')).toHaveValue('')
    expect(screen.getByLabelText('Reference for r-1')).toHaveValue('')
    expect(screen.getByLabelText('Reason code for r-1')).toHaveValue('OTHER')
  })

  it('does not count spaces as a reason or a reference', async () => {
    render(<Form onAct={vi.fn()} />)

    await userEvent.type(screen.getByLabelText('Reason for r-1'), '   ')
    await userEvent.type(screen.getByLabelText('Reference for r-1'), '   ')

    expect(screen.getByRole('button', { name: 'Act' })).toBeDisabled()
    expect(screen.getByTestId('referenced')).toHaveTextContent('false')
  })
})
