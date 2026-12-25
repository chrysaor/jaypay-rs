import { useSyncExternalStore } from 'react'

const kept = 'jaypay-time-zone'
const unset = 'UTC'
const dayMs = 86_400_000
const listeners = new Set<() => void>()

let chosen = known(readKept())

function known(name: string | null) {
  if (name === null) return unset
  try {
    new Intl.DateTimeFormat('en-US', { timeZone: name })
    return name
  } catch {
    return unset
  }
}

function readKept() {
  try {
    return localStorage.getItem(kept)
  } catch {
    return null
  }
}

function keep(name: string) {
  try {
    localStorage.setItem(kept, name)
  } catch {
    return
  }
}

function apply(name: string | null) {
  chosen = known(name)
  for (const changed of listeners) changed()
}

function changedElsewhere(event: StorageEvent) {
  if (event.key === kept || event.key === null) apply(event.newValue)
}

function subscribe(changed: () => void) {
  if (listeners.size === 0) window.addEventListener('storage', changedElsewhere)
  listeners.add(changed)
  return () => {
    listeners.delete(changed)
    if (listeners.size === 0) window.removeEventListener('storage', changedElsewhere)
  }
}

export function timeZone() {
  return chosen
}

export function chooseTimeZone(name: string) {
  apply(name)
  keep(chosen)
}

export function useTimeZone() {
  return useSyncExternalStore(subscribe, timeZone)
}

export function timeZones() {
  return [unset, ...Intl.supportedValuesOf('timeZone').filter((name) => name !== unset)]
}

function clockOf(at: number, zone: string) {
  const parts = new Intl.DateTimeFormat('en-US', {
    timeZone: zone,
    hourCycle: 'h23',
    year: 'numeric',
    month: 'numeric',
    day: 'numeric',
    hour: 'numeric',
    minute: 'numeric',
    second: 'numeric',
  }).formatToParts(at)
  const part = (type: Intl.DateTimeFormatPartTypes) => Number(parts.find((item) => item.type === type)?.value)
  return Date.UTC(part('year'), part('month') - 1, part('day'), part('hour'), part('minute'), part('second'))
}

export function dayOf(at: Date, zone = timeZone()) {
  return new Date(clockOf(at.getTime(), zone)).toISOString().slice(0, 10)
}

export function addDays(day: string, days: number) {
  return new Date(Date.parse(day) + days * dayMs).toISOString().slice(0, 10)
}

export function midnightOf(day: string, zone = timeZone()) {
  const clock = Date.parse(day)
  const candidates = [clock - dayMs, clock + dayMs].map((near) => new Date(clock - (clockOf(near, zone) - near)))
  const within = candidates.filter((at) => dayOf(at, zone) === day).sort((a, b) => a.getTime() - b.getTime())
  return within[0] ?? new Date(clock)
}
