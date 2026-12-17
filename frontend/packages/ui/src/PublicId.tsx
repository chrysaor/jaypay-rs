import { useEffect, useId, useRef, useState } from 'react'
import { REFUSED, copied, shortened } from './ids'

const COPIED_FOR_MS = 2000
const SHORTCUT = 'Ctrl+I or ⌘I copies it'

function CopyIcon({ done }: { done: boolean }) {
  return (
    <svg aria-hidden="true" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.6">
      {done ? (
        <path d="M3 8.5l3.2 3L13 4.5" />
      ) : (
        <>
          <rect x="5" y="5" width="8.5" height="8.5" rx="1.5" />
          <path d="M3 10.5V3.5A1 1 0 0 1 4 2.5h6.5" />
        </>
      )}
    </svg>
  )
}

export function PublicId({
  id,
  internal,
  fallback,
  whole = false,
}: {
  id: string | null
  internal?: number
  fallback?: number
  whole?: boolean
}) {
  const [open, setOpen] = useState(false)
  const [refused, setRefused] = useState<'public' | 'internal' | null>(null)
  const [refusals, setRefusals] = useState(0)
  const [justCopied, setJustCopied] = useState(false)
  const [said, setSaid] = useState('')
  const root = useRef<HTMLSpanElement>(null)
  const full = useRef<HTMLElement>(null)
  const inner = useRef<HTMLSpanElement>(null)
  const trigger = useRef<HTMLButtonElement>(null)
  const copyIcon = useRef<HTMLButtonElement>(null)
  const title = useId()

  useEffect(() => {
    if (!open) return
    const away = (event: MouseEvent) => {
      if (!root.current?.contains(event.target as Node)) setOpen(false)
    }
    const escape = (event: KeyboardEvent) => {
      if (event.key !== 'Escape') return
      const inside = root.current?.contains(document.activeElement) ?? false
      setOpen(false)
      if (inside) (trigger.current ?? copyIcon.current)?.focus()
    }
    document.addEventListener('mousedown', away)
    document.addEventListener('keydown', escape)
    return () => {
      document.removeEventListener('mousedown', away)
      document.removeEventListener('keydown', escape)
    }
  }, [open])

  useEffect(() => {
    if (!justCopied) return
    const done = setTimeout(() => { setJustCopied(false); }, COPIED_FOR_MS)
    return () => { clearTimeout(done); }
  }, [justCopied])

  useEffect(() => {
    const target = refused === 'internal' ? inner.current : full.current
    if (!open || refused === null || !target) return
    const range = document.createRange()
    range.selectNodeContents(target)
    const selection = window.getSelection()
    selection?.removeAllRanges()
    selection?.addRange(range)
  }, [open, refused, refusals])

  if (id === null) {
    const older = internal ?? fallback
    return older === undefined ? (
      <span className="public-id-none" aria-label="No public id yet">
        —
      </span>
    ) : (
      <span className="public-id">{internal === undefined ? older : `#${String(internal)}`}</span>
    )
  }

  const copy = async (which: 'public' | 'internal', text: string, shown: string) => {
    if (await copied(text)) {
      setRefused(null)
      setJustCopied(true)
      setSaid(`Copied ${shown}`)
    } else {
      setRefused(which)
      setRefusals((count) => count + 1)
      setOpen(true)
    }
  }

  return (
    <span className="public-id" ref={root} data-public-id={id} data-internal-id={internal}>
      {whole ? (
        <code className="public-id-whole">{id}</code>
      ) : (
        <button
          type="button"
          ref={trigger}
          className="public-id-short"
          aria-label={id}
          aria-expanded={open}
          onClick={() => { setOpen((shown) => !shown); }}
        >
          {shortened(id)}
        </button>
      )}
      <button
        type="button"
        ref={copyIcon}
        className="public-id-copy"
        aria-label="Copy public id"
        title={whole ? `Copy public id, ${SHORTCUT}` : 'Copy public id'}
        data-copied={justCopied ? 'true' : undefined}
        onClick={() => void copy('public', id, shortened(id))}
      >
        <CopyIcon done={justCopied} />
      </button>
      {internal !== undefined && <span className="public-id-internal">#{internal}</span>}
      {open && (
        <span className="public-id-pop" role="dialog" aria-labelledby={title}>
          <span id={title} className="public-id-pop-title">
            Public id
          </span>
          <code ref={full}>{id}</code>
          <button type="button" onClick={() => void copy('public', id, shortened(id))}>
            Copy
          </button>
          {internal !== undefined && (
            <>
              <span>
                Internal id <span ref={inner}>{internal}</span>
              </span>
              <button
                type="button"
                aria-label="Copy internal id"
                onClick={() => void copy('internal', String(internal), String(internal))}
              >
                Copy
              </button>
            </>
          )}
          {refused !== null && <span className="public-id-refused">{REFUSED}</span>}
        </span>
      )}
      <span className="visually-hidden" aria-live="polite">
        {said}
      </span>
    </span>
  )
}

export function CopiedNotice({ said }: { said: string }) {
  return (
    <span className="visually-hidden" aria-live="polite">
      {said}
    </span>
  )
}
