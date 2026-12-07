export function formatWaiting(seconds: number) {
  const minutes = Math.floor(seconds / 60)
  if (minutes < 1) return 'under a minute'
  const hours = Math.floor(minutes / 60)
  if (hours < 1) return `${String(minutes)} min`
  const days = Math.floor(hours / 24)
  return days < 1 ? `${String(hours)} h ${String(minutes % 60)} min` : `${String(days)} d ${String(hours % 24)} h`
}

export function formatEvery(seconds: number) {
  const hours = Math.floor(seconds / 3600)
  const minutes = Math.floor((seconds % 3600) / 60)
  const rest = seconds % 60
  return [hours ? `${String(hours)} h` : '', minutes ? `${String(minutes)} min` : '', rest ? `${String(rest)} s` : '']
    .filter(Boolean)
    .join(' ')
}
