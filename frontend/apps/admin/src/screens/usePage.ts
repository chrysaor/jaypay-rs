import { pageOf } from '@jaypay/ui/pages'
import { useSearchParams } from 'react-router'

export function usePage() {
  const [params, setParams] = useSearchParams()
  const page = pageOf(params.get('page'))
  const open = (nextPage: number) => {
    const next = new URLSearchParams(params)
    if (nextPage > 1) next.set('page', String(nextPage))
    else next.delete('page')
    setParams(next)
  }
  return { params, setParams, page, open }
}
