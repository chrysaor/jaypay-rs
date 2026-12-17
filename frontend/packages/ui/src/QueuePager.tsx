import type { useQueueMark } from './queueMark'

type Props = { mark: ReturnType<typeof useQueueMark>; nextAfter: string | null | undefined; busy: boolean; label: string }

export function QueuePager({ mark, nextAfter, busy, label }: Props) {
  if (mark.after === null && (nextAfter ?? null) === null) return null
  return (
    <nav className="pager" aria-label={label}>
      <button
        type="button"
        disabled={busy || mark.after === null}
        onClick={() => {
          mark.move(null)
        }}
      >
        Oldest
      </button>
      <button
        type="button"
        disabled={busy || (nextAfter ?? null) === null}
        onClick={() => {
          if (nextAfter) mark.move(nextAfter)
        }}
      >
        Next
      </button>
    </nav>
  )
}
