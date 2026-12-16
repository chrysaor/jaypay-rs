import { render, screen } from '@testing-library/react'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { describe, expect, it } from 'vitest'
import { StatusBadge } from './StatusBadge'
import { tones, type Tone } from './tones'

describe('StatusBadge', () => {
  it('shows a state in the colour of its tone', () => {
    render(
      <>
        <StatusBadge tone="ok">Succeeded</StatusBadge>
        <StatusBadge tone="danger">Failed</StatusBadge>
        <StatusBadge>ACTIVE</StatusBadge>
      </>,
    )

    expect(screen.getByText('Succeeded')).toHaveClass('badge', 'badge-ok')
    expect(screen.getByText('Failed')).toHaveClass('badge', 'badge-danger')
    expect(screen.getByText('ACTIVE')).toHaveAttribute('class', 'badge')
  })

  it('has one rule of the theme for each tone, so every site shows a tone the same way', () => {
    const theme = readFileSync(resolve(import.meta.dirname, 'theme.css'), 'utf8')
    const defined = [...theme.matchAll(/^\.badge-([a-z]+) \{/gm)].map(([, tone]) => tone as Tone)

    expect(defined).toEqual([...tones])
    expect(theme).toMatch(/^\.badge \{/m)
  })
})
