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

function listen(pick: (target: EventTarget | null, internal: boolean) => string | null, say: (said: string) => void) {
  const copy = (event: KeyboardEvent) => {
    if (event.key.toLowerCase() !== 'i' || !(event.ctrlKey || event.metaKey) || event.altKey) return
    if (typingIn(event.target)) return
    const text = pick(event.target, event.shiftKey)
    if (text === null) return
    event.preventDefault()
    void copied(text).then((done) => { say(done ? `Copied ${event.shiftKey ? text : shortened(text)}` : SHORTCUT_REFUSED); })
  }
  document.addEventListener('keydown', copy)
  return () => { document.removeEventListener('keydown', copy); }
}

function idOf(shown: HTMLElement | null | undefined, wantsInternal: boolean): string | null {
  if (!shown) return null
  return (wantsInternal ? shown.dataset.internalId : shown.dataset.publicId) ?? null
}

function focusedIn(target: EventTarget | null): HTMLElement | null {
  return target instanceof Element ? target.closest<HTMLElement>('[data-public-id]') : null
}

export function useCopyIdShortcut(id: string | null, internal?: number): string {
  const [said, setSaid] = useState('')
  useEffect(
    () =>
      listen((target, wantsInternal) => {
        const focused = focusedIn(target)
        if (focused) return idOf(focused, wantsInternal)
        return wantsInternal ? (internal === undefined ? null : String(internal)) : id
      }, setSaid),
    [id, internal],
  )
  return said
}

export function useRowIdShortcut(): string {
  const [said, setSaid] = useState('')
  useEffect(
    () =>
      listen((target, wantsInternal) => {
        if (!(target instanceof Element)) return null
        return idOf(focusedIn(target) ?? target.closest('tr, li')?.querySelector<HTMLElement>('[data-public-id]'), wantsInternal)
      }, setSaid),
    [],
  )
  return said
}
