type Props = { page: number; pages: number; onOpen: (page: number) => void }

export function Pager({ page, pages, busy = false, onOpen }: Props & { busy?: boolean }) {
  return (
    <nav className="pager" aria-label="Pages">
      <button
        type="button"
        disabled={page <= 1 || busy}
        onClick={() => {
          onOpen(page - 1)
        }}
      >
        Previous
      </button>
      <span>
        Page {page} of {pages}
      </span>
      <button
        type="button"
        disabled={page >= pages || busy}
        onClick={() => {
          onOpen(page + 1)
        }}
      >
        Next
      </button>
    </nav>
  )
}

export function PastLastPage({ page, pages, onOpen }: Props) {
  return (
    <p className="empty">
      There is no page {page}. The list ends at page {pages}.{' '}
      <button
        type="button"
        className="link-button"
        onClick={() => {
          onOpen(pages)
        }}
      >
        Go to page {pages}
      </button>
    </p>
  )
}
