import { useEffect, useState } from 'react'

export type Source<T> = {
  rows: readonly (readonly T[])[]
  more: boolean
  fetchMore: () => Promise<unknown>
  fetching: boolean
  failed: boolean
}

export function historyQuery(before: string | null) {
  return before === null ? '?size=50' : `?size=50&before=${encodeURIComponent(before)}`
}

export function timelinePages<T>(sources: readonly Pick<Source<T>, 'rows' | 'more'>[], at: (row: T) => number) {
  const read = sources.map((source) => Math.min(1, source.rows.length))
  const pages: T[][] = []
  let above = Number.POSITIVE_INFINITY
  for (;;) {
    const ends = sources.map((source, index) => {
      const taken = read[index] ?? 0
      if (taken >= source.rows.length && !source.more) return Number.NEGATIVE_INFINITY
      const oldest = source.rows.slice(0, taken).flat().at(-1)
      if (oldest === undefined) return Number.POSITIVE_INFINITY
      const time = at(oldest)
      return Number.isNaN(time) ? Number.NEGATIVE_INFINITY : time
    })
    const frontier = Math.max(Number.NEGATIVE_INFINITY, ...ends)
    if (frontier === Number.POSITIVE_INFINITY) return { pages, fetch: [] }
    const rows = sources
      .flatMap((source, index) => source.rows.slice(0, read[index]).flat())
      .filter((row) => at(row) > frontier && at(row) <= above)
      .sort((one, other) => at(other) - at(one))
    if (rows.length > 0) pages.push(rows)
    if (frontier === Number.NEGATIVE_INFINITY) return { pages, fetch: [] }
    const older = ends.flatMap((end, index) => (end === frontier ? [index] : []))
    if (older.length === 0) return { pages, fetch: [] }
    const unread = older.filter((index) => (read[index] ?? 0) >= (sources[index]?.rows.length ?? 0))
    if (unread.length > 0) return { pages, fetch: unread }
    for (const index of older) read[index] = (read[index] ?? 0) + 1
    above = frontier
  }
}

export function useTimeline<T>(sources: readonly Source<T>[], at: (row: T) => number) {
  const [wanted, setWanted] = useState(1)
  const { pages, fetch } = timelinePages(sources, at)
  const page = Math.max(1, Math.min(wanted, pages.length))
  const busy = sources.some((source) => source.fetching)
  const failed = sources.some((source) => source.failed)
  const reading = wanted > pages.length && fetch.length > 0 && !failed
  useEffect(() => {
    if (!reading || busy) return
    for (const index of fetch) void sources[index]?.fetchMore()
  }, [reading, busy, fetch, sources])
  return {
    shown: pages[page - 1] ?? [],
    page,
    busy: busy || reading,
    hasNewer: page > 1,
    hasOlder: page < pages.length || fetch.length > 0,
    newest: () => {
      setWanted(1)
    },
    newer: () => {
      setWanted(page - 1)
    },
    older: () => {
      setWanted(page + 1)
      if (failed && page >= pages.length) for (const index of fetch) void sources[index]?.fetchMore()
    },
  }
}
