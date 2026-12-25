const won = new Intl.NumberFormat('en-US', { style: 'currency', currency: 'KRW' })
const dateTime = new Intl.DateTimeFormat('en-US', { dateStyle: 'medium', timeStyle: 'short', timeZone: 'UTC' })

export function formatWon(amount: number) {
  return won.format(amount)
}

export function formatDateTime(value: string) {
  const date = new Date(value)
  return Number.isNaN(date.getTime()) ? value : `${dateTime.format(date)} UTC`
}
