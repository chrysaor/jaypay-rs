import { describe, expect, test } from 'vitest'
import { payoutLimitPage } from './settlementSite'

describe('the payout limit of a merchant on the settlement site', () => {
  test('on this machine is on the settlement site of the local stack', () => {
    for (const origin of ['http://localhost:8091', 'http://127.0.0.1:5174']) {
      expect(payoutLimitPage('4405', origin)).toBe('http://localhost:8097/payout-limits?merchant=4405')
    }
  })

  test('under admin.<zone> is on settlement.<zone>', () => {
    expect(payoutLimitPage('4405', 'https://admin.pay.example.net')).toBe('https://settlement.pay.example.net/payout-limits?merchant=4405')
  })

  test('keeps an id that is no number inside the query', () => {
    expect(payoutLimitPage('1&show=changes', 'https://admin.pay.example.net')).toBe(
      'https://settlement.pay.example.net/payout-limits?merchant=1%26show%3Dchanges',
    )
  })
})
