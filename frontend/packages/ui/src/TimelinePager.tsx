import type { useTimeline } from './timeline'

type Props = { timeline: ReturnType<typeof useTimeline>; label: string }

export function TimelinePager({ timeline, label }: Props) {
  if (!timeline.hasNewer && !timeline.hasOlder) return null
  return (
    <nav className="pager" aria-label={label}>
      <button type="button" disabled={!timeline.hasNewer || timeline.busy} onClick={timeline.newest}>
        Newest
      </button>
      <button type="button" disabled={!timeline.hasNewer || timeline.busy} onClick={timeline.newer}>
        Newer
      </button>
      <span aria-current="page">Page {timeline.page}</span>
      <button
        type="button"
        disabled={!timeline.hasOlder || timeline.busy}
        onClick={() => {
          void timeline.older()
        }}
      >
        Older
      </button>
    </nav>
  )
}
