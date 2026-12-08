import { createHmac, randomBytes } from 'node:crypto'
import { describe, expect, test } from 'vitest'
import { webhookIsGenuine } from './server'

function generated() {
  return `whsec_${randomBytes(32).toString('hex')}`
}

function signed(signingSecret: string, time: number, body: string) {
  return createHmac('sha256', signingSecret).update(`${String(time)}.${body}`).digest('hex')
}

const body = '{"id":"evt_1","type":"refund.succeeded","createdAt":"2026-12-07T01:00:00Z","data":{}}'
const now = new Date('2026-12-07T01:00:10Z')
const time = Math.floor(now.getTime() / 1000) - 10

describe('webhookIsGenuine', () => {
  test('takes a request JayPay signed with the secret of the endpoint', () => {
    const signingSecret = generated()

    expect(webhookIsGenuine({ signingSecret, signature: `t=${String(time)},v1=${signed(signingSecret, time, body)}`, body, now })).toBe(true)
    expect(webhookIsGenuine({ signingSecret, signature: `t=${String(time)},v1=${signed(signingSecret, time, body)}`, body: Buffer.from(body), now })).toBe(true)
  })

  test('takes either signature right after a rotation', () => {
    const before = generated()
    const after = generated()
    const signature = `t=${String(time)},v1=${signed(after, time, body)},v1=${signed(before, time, body)}`

    expect(webhookIsGenuine({ signingSecret: before, signature, body, now })).toBe(true)
    expect(webhookIsGenuine({ signingSecret: after, signature, body, now })).toBe(true)
    expect(webhookIsGenuine({ signingSecret: generated(), signature, body, now })).toBe(false)
  })

  test('refuses another body, another time and another secret', () => {
    const signingSecret = generated()
    const signature = `t=${String(time)},v1=${signed(signingSecret, time, body)}`

    expect(webhookIsGenuine({ signingSecret, signature, body: `${body} `, now })).toBe(false)
    expect(webhookIsGenuine({ signingSecret, signature: signature.replace(`t=${String(time)}`, `t=${String(time + 1)}`), body, now })).toBe(false)
    expect(webhookIsGenuine({ signingSecret: generated(), signature, body, now })).toBe(false)
  })

  test('refuses a request signed more than five minutes away from now', () => {
    const signingSecret = generated()
    for (const [seconds, genuine] of [[-301, false], [-300, true], [300, true], [301, false]] as const) {
      const at = Math.floor(now.getTime() / 1000) + seconds

      expect(webhookIsGenuine({ signingSecret, signature: `t=${String(at)},v1=${signed(signingSecret, at, body)}`, body, now }), String(seconds)).toBe(genuine)
    }
  })

  test('refuses a header that is missing or is not a signature', () => {
    const signingSecret = generated()
    const good = signed(signingSecret, time, body)
    for (const signature of [undefined, null, '', 'v1=' + good, `t=${String(time)}`, `t=soon,v1=${good}`, `t=${String(time)},v1=${good.slice(2)}`, `t=${String(time)},v0=${good}`]) {
      expect(webhookIsGenuine({ signingSecret, signature, body, now }), String(signature)).toBe(false)
    }
  })

  test('refuses everything without a secret', () => {
    expect(webhookIsGenuine({ signingSecret: '', signature: `t=${String(time)},v1=${signed('', time, body)}`, body, now })).toBe(false)
  })
})
