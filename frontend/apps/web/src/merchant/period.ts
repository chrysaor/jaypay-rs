import { addDays, dayOf, midnightOf } from '@jaypay/ui/timeZone'
import type { Figures, Period } from '../api/merchant'

const dayMs = 86_400_000

export function periodOf(first: string, last: string): Period {
  return { from: midnightOf(first).toISOString(), to: midnightOf(addDays(last, 1)).toISOString() }
}

export function daysOf(period: Period) {
  return Math.round((new Date(period.to).getTime() - new Date(period.from).getTime()) / dayMs)
}

export function previousPeriod(period: Period): Period {
  const first = addDays(dayOf(new Date(period.from)), -daysOf(period))
  return { from: midnightOf(first).toISOString(), to: period.from }
}

export function lastDays(days: number, now = new Date()) {
  const last = dayOf(now)
  return { first: addDays(last, 1 - days), last }
}

export function change(now: number, before: number) {
  if (before === 0) return 'n/a'
  const percent = ((now - before) / Math.abs(before)) * 100
  return `${percent >= 0 ? '+' : ''}${percent.toFixed(1)}%`
}

export function share(part: number, whole: number) {
  return whole === 0 ? 'n/a' : `${((part / whole) * 100).toFixed(1)}%`
}

export function averagePayoutTime({ timedPayouts, secondsToPayout }: Pick<Figures, 'timedPayouts' | 'secondsToPayout'>) {
  if (timedPayouts === 0) return 'n/a'
  const hours = secondsToPayout / timedPayouts / 3600
  return hours < 48 ? `${hours.toFixed(1)} h` : `${(hours / 24).toFixed(1)} d`
}
