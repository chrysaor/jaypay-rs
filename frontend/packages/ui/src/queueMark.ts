import { useSearchParams } from 'react-router'

export function useQueueMark(name: string) {
  const [params, setParams] = useSearchParams()
  const after = params.get(name)
  const move = (to: string | null) => {
    setParams((current) => {
      const next = new URLSearchParams(current)
      if (to === null) next.delete(name)
      else next.set(name, to)
      return next
    })
  }
  return { after, move }
}
