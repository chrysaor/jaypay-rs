import { OutcomeUnknown, postJson, request } from '@jaypay/api/client'
import { afterEach, describe, expect, it, vi } from 'vitest'

function answerThatBreaks(status: number) {
  return {
    ok: status < 400,
    status,
    headers: new Headers(),
    text: () => Promise.reject(new TypeError('network error')),
  } as unknown as Response
}

describe('an answer whose body is lost', () => {
  afterEach(() => vi.unstubAllGlobals())

  it('leaves a change unknown when the body of a success breaks off', async () => {
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue(answerThatBreaks(201)))

    await expect(request('money', '/ledger/adjustment-requests', postJson({}))).rejects.toBeInstanceOf(OutcomeUnknown)
  })

  it('leaves a change unknown when the body of a refusal breaks off', async () => {
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue(answerThatBreaks(500)))

    await expect(request('money', '/ledger/adjustment-requests', postJson({}))).rejects.toBeInstanceOf(OutcomeUnknown)
  })

  it('says a read failed, not that its outcome is unknown', async () => {
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue(answerThatBreaks(200)))

    const read = request('money', '/ledger/holds')
    await expect(read).rejects.toThrow()
    await expect(read).rejects.not.toBeInstanceOf(OutcomeUnknown)
  })
})
