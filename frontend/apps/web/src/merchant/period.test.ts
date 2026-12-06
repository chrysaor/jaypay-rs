import { describe, expect, it } from 'vitest'
import { averagePayoutTime, change, daysOf, periodOf, previousPeriod, share } from './period'

describe('a period of the merchant console', () => {
  it('runs from the start of its first day to the start of the day after its last day', () => {
    const period = periodOf('2026-11-01', '2026-11-30')
    expect(new Date(period.from).getDate()).toBe(1)
    expect(new Date(period.from).getHours()).toBe(0)
    expect(new Date(period.to).getDate()).toBe(1)
    expect(new Date(period.to).getMonth()).toBe(11)
    expect(daysOf(period)).toBe(30)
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
