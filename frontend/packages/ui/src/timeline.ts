export type Loaded<T> = { rows: readonly T[]; more: boolean }

export function historyQuery(before: string | null) {
  return before === null ? '?size=50' : `?size=50&before=${encodeURIComponent(before)}`
}

export function withoutGaps<T>(sources: readonly Loaded<T>[], at: (row: T) => number) {
  const ends = sources.map((source) => {
    if (!source.more) return Number.NEGATIVE_INFINITY
    const oldest = source.rows.at(-1)
    return oldest === undefined ? Number.POSITIVE_INFINITY : at(oldest)
  })
  const frontier = Math.max(Number.NEGATIVE_INFINITY, ...ends)
  const shown = sources
    .flatMap((source) => source.rows)
    .filter((row) => at(row) >= frontier)
    .sort((one, other) => at(other) - at(one))
  const older = ends.flatMap((end, index) => (sources[index]?.more === true && end === frontier ? [index] : []))
  return { shown, older }
}
