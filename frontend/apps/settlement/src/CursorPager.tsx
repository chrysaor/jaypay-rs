import type { useTrail } from './useTrail'

type Props = { trail: ReturnType<typeof useTrail>; nextBefore: number | null | undefined; busy: boolean }

export function CursorPager({ trail, nextBefore, busy }: Props) {
  if (trail.page === 1 && (nextBefore === null || nextBefore === undefined)) return null
  return (
    <nav className="pager" aria-label="Pages">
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
