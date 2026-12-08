import { describe, expect, test } from 'vitest'
import { returnAddress } from './returnUrl'

const sessionId = `cs_${'0a'.repeat(16)}`

describe('the address a checkout returns to', () => {
  test('carries the session id as a query parameter', () => {
    expect(returnAddress('https://shop.example.com/orders/done', sessionId)).toBe(`https://shop.example.com/orders/done?sessionId=${sessionId}`)
  })

  test('keeps the query and the fragment the shop sent', () => {
    expect(returnAddress('https://shop.example.com/done?order=17&lang=ko#receipt', sessionId)).toBe(
      `https://shop.example.com/done?order=17&lang=ko&sessionId=${sessionId}#receipt`,
    )
  })

  test('replaces a session id the shop sent with the one of this session', () => {
    expect(returnAddress('https://shop.example.com/done?sessionId=cs_other', sessionId)).toBe(`https://shop.example.com/done?sessionId=${sessionId}`)
  })

  test('takes plain HTTP only for this machine', () => {
    expect(returnAddress('http://localhost:8095/done', sessionId)).toBe(`http://localhost:8095/done?sessionId=${sessionId}`)
    expect(returnAddress('http://127.0.0.1:8095/done', sessionId)).toBe(`http://127.0.0.1:8095/done?sessionId=${sessionId}`)
    expect(returnAddress('http://shop.example.com/done', sessionId)).toBeNull()
    expect(returnAddress('http://localhost.example.com/done', sessionId)).toBeNull()
  })

  test.each([
    'javascript:alert(1)',
    'JavaScript:alert(1)//https://shop.example.com',
    ' javascript:alert(1)',
    'data:text/html,<script>alert(1)</script>',
    'vbscript:msgbox(1)',
    'blob:https://shop.example.com/1',
    'file:///etc/passwd',
    'ftp://shop.example.com/done',
    '//shop.example.com/done',
    '/done',
    'shop.example.com/done',
    'https://',
    'https://user@shop.example.com/done',
    'https://user:word@shop.example.com/done',
    '',
  ])('refuses %j', (address) => {
    expect(returnAddress(address, sessionId)).toBeNull()
  })
})
