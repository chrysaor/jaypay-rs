import { describe, expect, test } from 'vitest'
import { siteAddresses } from './console'

describe('siteAddresses', () => {
  test('on this machine names the customer site of the local stack', () => {
    for (const origin of ['http://localhost:8099', 'http://127.0.0.1:5178']) {
      expect(siteAddresses(origin)).toEqual({ console: 'http://localhost:8090/merchant', api: 'http://localhost:8090/api/payment' })
    }
  })

  test('under developers.<zone> names app.<zone>', () => {
    expect(siteAddresses('https://developers.pay.example.net')).toEqual({
      console: 'https://app.pay.example.net/merchant',
      api: 'https://app.pay.example.net/api/payment',
    })
  })

  test('anywhere else names the customer site of the local stack', () => {
    expect(siteAddresses('https://docs.example.net').api).toBe('http://localhost:8090/api/payment')
  })
})
