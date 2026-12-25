import { act, render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { formatDateTime, formatTime } from './format'
import { chooseTimeZone, midnightOf, timeZone, useTimeZone } from './timeZone'
import { TimeZoneSetting } from './TimeZoneSetting'

const lateInUtc = '2026-12-25T16:09:06Z'

function Site() {
  useTimeZone()
  return (
    <>
      <TimeZoneSetting />
      <output>{formatDateTime(lateInUtc)}</output>
    </>
  )
}

beforeEach(() => {
  localStorage.clear()
})

afterEach(() => {
  act(() => {
    chooseTimeZone('UTC')
  })
})

describe('the times of a site', () => {
  it('are in UTC and say so when nothing is chosen', () => {
    expect(timeZone()).toBe('UTC')
    expect(formatDateTime(lateInUtc)).toMatch(/^Dec 25, 2026, 4:09\sPM UTC$/)
    expect(formatTime(lateInUtc)).toMatch(/^4:09:06\sPM UTC$/)
  })

  it('move to the chosen zone, over the change of the day, and name it', async () => {
    render(<Site />)
    await userEvent.selectOptions(screen.getByLabelText('Times in'), 'Asia/Seoul')
    expect(screen.getByRole('status')).toHaveTextContent(/^Dec 26, 2026, 1:09\sAM Asia\/Seoul$/)
    expect(formatTime(lateInUtc)).toMatch(/^1:09:06\sAM Asia\/Seoul$/)
  })

  it('stay in the chosen zone after a reload', async () => {
    chooseTimeZone('Asia/Seoul')
    vi.resetModules()
    const reloaded = await import('./timeZone')
    expect(reloaded.timeZone()).toBe('Asia/Seoul')
  })

  it('are in UTC when the kept name is not a time zone', async () => {
    localStorage.setItem('jaypay-time-zone', 'Asia/Soul')
    vi.resetModules()
    const reloaded = await import('./timeZone')
    expect(reloaded.timeZone()).toBe('UTC')
  })

  it('follow a choice made in another tab', () => {
    render(<Site />)
    act(() => {
      window.dispatchEvent(new StorageEvent('storage', { key: 'jaypay-time-zone', newValue: 'Asia/Tokyo' }))
    })
    expect(screen.getByRole('status')).toHaveTextContent('Asia/Tokyo')
  })

  it('leave a missing time and a value that is no time as they are', () => {
    expect(formatDateTime(null)).toBe('-')
    expect(formatDateTime('soon')).toBe('soon')
  })
})

describe('the midnight of a day', () => {
  it.each([
    ['2026-12-26', 'UTC', '2026-12-26T00:00:00.000Z'],
    ['2026-12-26', 'Asia/Seoul', '2026-12-25T15:00:00.000Z'],
    ['2026-03-08', 'America/New_York', '2026-03-08T05:00:00.000Z'],
    ['2026-03-09', 'America/New_York', '2026-03-09T04:00:00.000Z'],
    ['2026-04-24', 'Africa/Cairo', '2026-04-23T22:00:00.000Z'],
    ['2026-11-01', 'America/Havana', '2026-11-01T04:00:00.000Z'],
  ])('of %s in %s is %s', (day, zone, instant) => {
    expect(midnightOf(day, zone).toISOString()).toBe(instant)
  })
})
