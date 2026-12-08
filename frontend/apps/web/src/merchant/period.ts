import type { Figures, Period } from '../api/merchant'

const dayMs = 86_400_000

function startOfDay(date: string) {
  const [year = 0, month = 1, day = 1] = date.split('-').map(Number)
  return new Date(year, month - 1, day)
}

export function periodOf(first: string, last: string): Period {
  const end = startOfDay(last)
  end.setDate(end.getDate() + 1)
  return { from: startOfDay(first).toISOString(), to: end.toISOString() }
}

export function daysOf(period: Period) {
  return Math.round((new Date(period.to).getTime() - new Date(period.from).getTime()) / dayMs)
}

export function previousPeriod(period: Period): Period {
  const from = new Date(period.from)
  from.setDate(from.getDate() - daysOf(period))
  return { from: from.toISOString(), to: period.from }
}

function localDate(date: Date) {
  const pad = (value: number) => String(value).padStart(2, '0')
  return `${String(date.getFullYear())}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`
}

export function lastDays(days: number, today = new Date()) {
  const first = new Date(today)
  first.setDate(first.getDate() - (days - 1))
  return { first: localDate(first), last: localDate(today) }
}

export function timeZone() {
  return Intl.DateTimeFormat().resolvedOptions().timeZone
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
