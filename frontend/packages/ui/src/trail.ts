import { useSearchParams } from 'react-router'

function trailOf(text: string | null) {
  const steps = (text ?? '').split(',')
  return steps.every((step) => /^[1-9][0-9]*$/.test(step)) ? steps.map(Number) : []
}

export function beforeOf(before: number | null) {
  return before === null ? '' : `?before=${String(before)}`
}

export function pageQuery(before: number | null) {
  return before === null ? '?size=50' : `?size=50&before=${String(before)}`
}

export function useMarkTrail(name = 'trail', isMark: (mark: string) => boolean = () => true) {
  const [params, setParams] = useSearchParams()
  const marks = params.getAll(name).filter((mark) => mark !== '')
  const trail = marks.every(isMark) ? marks : []
  const move = (next: string[]) => {
    const changed = new URLSearchParams(params)
    changed.delete(name)
    for (const mark of next) changed.append(name, mark)
    setParams(changed)
  }
  return {
    before: trail.at(-1) ?? null,
    page: trail.length + 1,
    newest: () => {
      move([])
    },
    newer: () => {
      move(trail.slice(0, -1))
    },
    older: (before: string) => {
      move([...trail, before])
    },
  }
}

export function useTrail(name = 'trail') {
  const [params, setParams] = useSearchParams()
  const trail = trailOf(params.get(name))
  const move = (next: number[]) => {
    const changed = new URLSearchParams(params)
    if (next.length > 0) changed.set(name, next.join(','))
    else changed.delete(name)
    setParams(changed)
  }
  return {
    before: trail.at(-1) ?? null,
    page: trail.length + 1,
    newest: () => {
      move([])
    },
    newer: () => {
      move(trail.slice(0, -1))
    },
    older: (before: number) => {
      move([...trail, before])
    },
  }
}
