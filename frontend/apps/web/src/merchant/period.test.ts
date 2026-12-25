import { chooseTimeZone } from '@jaypay/ui/timeZone'
import { afterEach, describe, expect, it } from 'vitest'
import { averagePayoutTime, change, daysOf, lastDays, periodOf, previousPeriod, share } from './period'

afterEach(() => {
  chooseTimeZone('UTC')
})

describe('a period of the merchant console', () => {
  it('runs from the start of its first day to the start of the day after its last day', () => {
    const period = periodOf('2026-11-01', '2026-11-30')
    expect(period).toEqual({ from: '2026-11-01T00:00:00.000Z', to: '2026-12-01T00:00:00.000Z' })
    expect(daysOf(period)).toBe(30)
  })

  it('begins at the midnight of the chosen time zone', () => {
    chooseTimeZone('Asia/Seoul')
    expect(periodOf('2026-11-01', '2026-11-30')).toEqual({ from: '2026-10-31T15:00:00.000Z', to: '2026-11-30T15:00:00.000Z' })
  })

  it('ends today in the chosen time zone', () => {
    const now = new Date('2026-12-25T16:00:00Z')
    expect(lastDays(7, now)).toEqual({ first: '2026-12-19', last: '2026-12-25' })
    chooseTimeZone('Asia/Seoul')
    expect(lastDays(7, now)).toEqual({ first: '2026-12-20', last: '2026-12-26' })
  })

  it('is compared with as many days before it when the clock changes between them', () => {
    chooseTimeZone('America/New_York')
    const before = previousPeriod(periodOf('2026-03-08', '2026-03-14'))
    expect(before).toEqual({ from: '2026-03-01T05:00:00.000Z', to: '2026-03-08T05:00:00.000Z' })
  })

  it('is compared with the period of the same length right before it', () => {
    const period = periodOf('2026-11-08', '2026-11-14')
    const before = previousPeriod(period)
    expect(before.to).toBe(period.from)
    expect(daysOf(before)).toBe(7)
  })

  it('shows a change, a share and an average that have nothing to divide by as not available', () => {
    expect(change(150, 100)).toBe('+50.0%')
    expect(change(50, 100)).toBe('-50.0%')
    expect(change(10, 0)).toBe('n/a')
    expect(share(1, 4)).toBe('25.0%')
    expect(share(0, 0)).toBe('n/a')
    expect(averagePayoutTime({ timedPayouts: 2, secondsToPayout: 7200 })).toBe('1.0 h')
    expect(averagePayoutTime({ timedPayouts: 4, secondsToPayout: 4 * 3 * 86400 })).toBe('3.0 d')
    expect(averagePayoutTime({ timedPayouts: 0, secondsToPayout: 0 })).toBe('n/a')
  })
})
