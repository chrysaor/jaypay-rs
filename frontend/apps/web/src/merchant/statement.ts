import type { Statement } from '../api/merchant'

const formulaStarts = ['=', '+', '-', '@', '\t', '\r']

export function cell(value: string | number | null) {
  if (value === null) return ''
  if (typeof value === 'number') return Number.isInteger(value) ? String(value) : ''
  const guarded = formulaStarts.some((start) => value.startsWith(start)) ? `'${value}` : value
  return /[",\r\n]/.test(guarded) ? `"${guarded.replaceAll('"', '""')}"` : guarded
}

function row(values: (string | number | null)[]) {
  return values.map(cell).join(',')
}

function added(statement: Statement) {
  const sum = (kind: 'SALE' | 'REFUND', pick: (line: Statement['lines'][number]) => number | null) =>
    statement.lines.filter((line) => line.kind === kind).reduce((total, line) => total + (pick(line) ?? 0), 0)
  return {
    sales: sum('SALE', (line) => line.amount),
    fees: sum('SALE', (line) => line.fee),
    refunds: sum('REFUND', (line) => line.amount),
    feesBack: sum('REFUND', (line) => line.feeBack),
    net: statement.lines.reduce((total, line) => total + line.net, 0),
  }
}

const names = { sales: 'sales', fees: 'fees', refunds: 'refunds', feesBack: 'fees back' } as const

export function statementProblems(statement: Statement) {
  const sums = added(statement)
  const problems = (Object.keys(names) as (keyof typeof names)[])
    .filter((total) => sums[total] !== statement[total])
    .map((total) => `The ${names[total]} lines add up to ${String(sums[total])}, not to the total of ${String(statement[total])}.`)
  if (sums.net !== statement.net) problems.push(`The lines add up to a net of ${String(sums.net)}, not to the total of ${String(statement.net)}.`)
  return problems
}

export function statementCsv(statement: Statement) {
  const lines = [
    row(['kind', 'paymentId', 'refundId', 'at', 'amount', 'fee', 'feeBack', 'net', 'orderId']),
    ...statement.lines.map((line) => row([line.kind, line.paymentId, line.refundId, line.at, line.amount, line.fee, line.feeBack, line.net, line.orderId ?? null])),
    '',
    row(['merchantId', statement.merchantId]),
    row(['from', statement.from]),
    row(['to', statement.to]),
    row(['sales', statement.sales]),
    row(['fees', statement.fees]),
    row(['refunds', statement.refunds]),
    row(['feesBack', statement.feesBack]),
    row(['net', statement.net]),
  ]
  return `${lines.join('\r\n')}\r\n`
}
