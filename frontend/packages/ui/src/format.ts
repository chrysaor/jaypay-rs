import { timeZone } from './timeZone'

const won = new Intl.NumberFormat('en-US', { style: 'currency', currency: 'KRW' })

export function formatWon(amount: number) {
  return won.format(amount)
}

function inZone(value: string | number, style: Intl.DateTimeFormatOptions) {
  const date = new Date(value)
  if (Number.isNaN(date.getTime())) return String(value)
  const zone = timeZone()
  return `${new Intl.DateTimeFormat('en-US', { ...style, timeZone: zone }).format(date)} ${zone}`
}

export function formatDateTime(value: string | number | null | undefined) {
  if (value === null || value === undefined) return '-'
  return inZone(value, { dateStyle: 'medium', timeStyle: 'short' })
}

export function formatTime(value: string) {
  return inZone(value, { timeStyle: 'medium' })
}
