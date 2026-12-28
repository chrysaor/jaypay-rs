import { useSearchParams } from 'react-router'

function isId(step: string) {
  return /^[1-9][0-9]*$/.test(step)
}

export function beforeOf(before: number | null) {
  return before === null ? '' : `?before=${String(before)}`
}

export function pageQuery(before: number | null) {
  return before === null ? '?size=50' : `?size=50&before=${String(before)}`
}

export function useMarkTrail(name = 'trail') {
  const [params, setParams] = useSearchParams()
  const trail = params.getAll(name).filter((mark) => mark !== '')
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

export function useStepTrail(isStep: (step: string) => boolean, name = 'trail') {
  const [params, setParams] = useSearchParams()
  const steps = (params.get(name) ?? '').split(',')
  const trail = steps.every(isStep) ? steps : []
  const move = (next: string[]) => {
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
    older: (before: string) => {
      move([...trail, before])
    },
  }
}

export function useTrail(name = 'trail') {
  const { before, older, ...pages } = useStepTrail(isId, name)
  return {
    ...pages,
    before: before === null ? null : Number(before),
    older: (next: number) => {
      older(String(next))
    },
  }
}
