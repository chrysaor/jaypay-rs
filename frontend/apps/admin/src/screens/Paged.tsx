import { Pager, PastLastPage } from '@jaypay/ui/Pager'
import { rowsOfPage } from '@jaypay/ui/pages'
import type { ReactNode } from 'react'
import { usePage } from './usePage'

export function Paged<Row>({ rows, children }: { rows: Row[]; children: (shown: Row[]) => ReactNode }) {
  const { page, open } = usePage()
  const shown = rowsOfPage(rows, page)
  if (rows.length > 0 && shown.length === 0) return <PastLastPage page={page} total={rows.length} onOpen={open} />
  return (
    <>
      {children(shown)}
      <Pager page={page} total={rows.length} onOpen={open} />
    </>
  )
}
