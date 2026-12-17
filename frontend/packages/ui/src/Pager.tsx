import { pageCount, pageSize } from './pages'

type Props = { page: number; total: number; onOpen: (page: number) => void }

function rangeOf(page: number, total: number) {
  const first = (page - 1) * pageSize + 1
  const last = Math.min(page * pageSize, total)
  return `Rows ${String(first)}–${String(last)} of ${String(total)}`
}

export function Pager({ page, total, busy = false, onOpen }: Props & { busy?: boolean }) {
  const pages = pageCount(total)
  if (pages === 1) return null
  const step = (label: string, target: number, disabled: boolean) => (
    <button
      type="button"
      disabled={disabled || busy}
      onClick={() => {
        onOpen(target)
      }}
    >
      {label}
    </button>
  )
  return (
    <nav className="pager" aria-label="Pages">
      {step('First', 1, page <= 1)}
      {step('Previous', page - 1, page <= 1)}
      <span aria-current="page">
        Page {page} of {pages}
      </span>
      {step('Next', page + 1, page >= pages)}
      {step('Last', pages, page >= pages)}
      <span className="pager-range">{rangeOf(page, total)}</span>
    </nav>
  )
}

export function PastLastPage({ page, total, onOpen }: Props) {
  const pages = pageCount(total)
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
