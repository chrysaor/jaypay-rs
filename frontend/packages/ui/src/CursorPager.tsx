import type { useTrail } from './trail'

type Trail<M> = Pick<ReturnType<typeof useTrail>, 'page' | 'newest' | 'newer'> & { older: (before: M) => void }

type Props<M> = { trail: Trail<M>; nextBefore: M | null | undefined; busy: boolean; label?: string }

export function CursorPager<M extends number | string>({ trail, nextBefore, busy, label = 'Pages' }: Props<M>) {
  if (trail.page === 1 && (nextBefore === null || nextBefore === undefined)) return null
  return (
    <nav className="pager" aria-label={label}>
      <button type="button" disabled={trail.page === 1 || busy} onClick={trail.newest}>
        Newest
      </button>
      <button type="button" disabled={trail.page === 1 || busy} onClick={trail.newer}>
        Newer
      </button>
      <span aria-current="page">Page {trail.page}</span>
      <button
        type="button"
        disabled={nextBefore === null || nextBefore === undefined || busy}
        onClick={() => {
          if (nextBefore !== null && nextBefore !== undefined) trail.older(nextBefore)
        }}
      >
        Older
      </button>
    </nav>
  )
}
