import { describe, expect, it } from 'vitest'
import type { Statement } from '../api/merchant'
import { cell, statementCsv, statementProblems } from './statement'

function statement(overrides: Partial<Statement> = {}): Statement {
  return {
    merchantId: '7',
    from: '2026-11-01T00:00:00Z',
    to: '2026-12-01T00:00:00Z',
    lines: [
      { kind: 'SALE', paymentId: 1, refundId: null, at: '2026-11-02T01:00:00Z', amount: 10000, fee: 300, feeBack: null, net: 9700, orderId: 'order-1' },
      { kind: 'SALE', paymentId: 2, refundId: null, at: '2026-11-03T01:00:00Z', amount: 5000, fee: 150, feeBack: null, net: 4850, orderId: null },
      { kind: 'REFUND', paymentId: 1, refundId: 9, at: '2026-11-04T01:00:00Z', amount: 2000, fee: null, feeBack: 60, net: -1940, orderId: 'order-1' },
    ],
    sales: 15000,
    fees: 450,
    refunds: 2000,
    feesBack: 60,
    net: 12610,
    ...overrides,
  }
}

function rows(csv: string) {
  return csv
    .trimEnd()
    .split('\r\n')
    .map((row) => row.split(','))
}

describe('the statement as CSV', () => {
  it('has lines that add up to the totals it ends with', () => {
    const table = rows(statementCsv(statement()))
    const lines = table.slice(1).filter((row) => row[0] === 'SALE' || row[0] === 'REFUND')
    const total = (name: string) => Number(table.find((row) => row[0] === name)?.[1])
    const column = (kind: string, index: number) => lines.filter((row) => row[0] === kind).reduce((sum, row) => sum + Number(row[index]), 0)

    expect(table[0]).toEqual(['kind', 'paymentId', 'refundId', 'at', 'amount', 'fee', 'feeBack', 'net', 'orderId'])
    expect(lines.map((row) => row[8])).toEqual(['order-1', '', 'order-1'])
    expect(lines).toHaveLength(3)
    expect(column('SALE', 4)).toBe(total('sales'))
    expect(column('SALE', 5)).toBe(total('fees'))
    expect(column('REFUND', 4)).toBe(total('refunds'))
    expect(column('REFUND', 6)).toBe(total('feesBack'))
    expect(lines.reduce((sum, row) => sum + Number(row[7]), 0)).toBe(total('net'))
  })

  it('reports a statement whose lines do not add up to its totals', () => {
    expect(statementProblems(statement())).toEqual([])
    expect(statementProblems(statement({ sales: 15001, net: 12611 }))).toEqual([
      'The sales lines add up to 15000, not to the total of 15001.',
      'The lines add up to a net of 12610, not to the total of 12611.',
    ])
  })

  it('keeps a spreadsheet from reading a text cell as a formula', () => {
    expect(cell('=HYPERLINK("http://x")')).toBe(`"'=HYPERLINK(""http://x"")"`)
    expect(cell('+1')).toBe("'+1")
    expect(cell('-1')).toBe("'-1")
    expect(cell('@SUM(A1)')).toBe("'@SUM(A1)")
    expect(cell('\tcmd')).toBe("'\tcmd")
    expect(cell('a,b')).toBe('"a,b"')
    expect(cell(-1940)).toBe('-1940')
    expect(cell(null)).toBe('')
  })
})
