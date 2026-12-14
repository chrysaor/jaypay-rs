export const pageSize = 20

export function pageOf(value: string | null) {
  const page = Number(value)
  return Number.isInteger(page) && page > 1 ? page : 1
}

export function pageCount(total: number) {
  return Math.max(1, Math.ceil(total / pageSize))
}

export function rowsOfPage<Row>(rows: Row[], page: number) {
  return rows.slice((page - 1) * pageSize, page * pageSize)
}
