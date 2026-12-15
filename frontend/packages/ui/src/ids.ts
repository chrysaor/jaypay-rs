import { useEffect, useState } from 'react'

export const REFUSED = 'The browser refused to copy. Press Ctrl+C or ⌘C to copy the selected id.'
export const SHORTCUT_REFUSED = 'The browser refused to copy. Use the Copy button next to the id.'

export function shortened(id: string): string {
  const cut = id.indexOf('_') + 1
  const hex = id.slice(cut)
  if (hex.length <= 12) return id
  return `${id.slice(0, cut)}${hex.slice(0, 4)}…${hex.slice(-8)}`
}

export function pastedId(text: string): string {
  return text.trim()
}

export async function copied(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text)
    return true
  } catch {
    return false
  }
}

function typingIn(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false
  if (target.isContentEditable) return true
  if (target instanceof HTMLTextAreaElement || target instanceof HTMLSelectElement) return true
  if (!(target instanceof HTMLInputElement)) return false
  return !['button', 'checkbox', 'radio', 'submit', 'reset', 'range', 'color', 'file'].includes(target.type)
}

export function useCopyIdShortcut(id: string | null, internal?: number): string {
  const [said, setSaid] = useState('')
  useEffect(() => {
    const copy = (event: KeyboardEvent) => {
      if (event.key.toLowerCase() !== 'i' || !(event.ctrlKey || event.metaKey) || event.altKey) return
      if (typingIn(event.target)) return
      const text = event.shiftKey ? (internal === undefined ? null : String(internal)) : id
      if (text === null) return
      event.preventDefault()
      void copied(text).then((done) => { setSaid(done ? `Copied ${event.shiftKey ? text : shortened(text)}` : SHORTCUT_REFUSED); })
    }
    document.addEventListener('keydown', copy)
    return () => { document.removeEventListener('keydown', copy); }
  }, [id, internal])
  return said
}

