import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import {
  approvalWhys,
  evidenceReasonCodes,
  merchantUnpaidReasons,
  payoutStopCauses,
  payoutWaits,
  unpaidReasons,
  bankAnswers,
  bankRefusalOf,
  bankRefusals,
  refundApprovalReasons,
  refundRefusalReasons,
  refundRefusals,
  requesterKinds,
  topUpRefusalAdvice,
  topUpRefusalAdviceOf,
  transferStatuses,
  wordsOf,
  type Words,
} from './words'
import { describe, expect, test } from 'vitest'

const contract = readFileSync(resolve(import.meta.dirname, '../../../../docs/api-contract.md'), 'utf8')

function valuesOf(field: string) {
  const escaped = field.replace(/[[\].]/g, (character) => `\\${character}`)
  const rows = contract.matchAll(new RegExp(`^\\| \`${escaped}\` \\| \`one of ([A-Z0-9_, ]+)\``, 'gm'))
  return new Set([...rows].flatMap((row) => (row[1] ?? '').split(',').map((value) => value.trim())))
}

const fields: [string, Words][] = [
  ['reviews[].refundRefusal', refundRefusals],
  ['reviews[].bankAnswer', bankAnswers],
  ['refusalCode', bankRefusals],
  ['topUps[].refusalCode', topUpRefusalAdvice],
  ['refunds[].approvalReason', refundApprovalReasons],
  ['refunds[].refusalReason', refundRefusalReasons],
  ['refunds[].requesterKind', requesterKinds],
  ['ourStatus', transferStatuses],
  ['approvals[].why', approvalWhys],
  ['reasonCode', evidenceReasonCodes],
  ['payments[].unpaidReason', unpaidReasons],
  ['stops[].cause', payoutStopCauses],
  ['waits[].reason', payoutWaits],
]

describe('the words of the codes the API answers', () => {
  test.each(fields)('%s has words for every value of the API contract and for no other', (field, words) => {
    const values = valuesOf(field)
    expect(values.size).toBeGreaterThan(0)
    expect(Object.keys(words).sort()).toEqual([...values].sort())
  })

  test('a merchant reads words for every reason a payment or a payout of it waits, and for no other', () => {
    const values = new Set([...valuesOf('payments[].unpaidReason'), ...valuesOf('payouts[].notPaidReason')])
    expect(Object.keys(merchantUnpaidReasons).sort()).toEqual([...values].sort())
  })

  test('a merchant sees that payout confirmation is pending without attributing the delay to the bank', () => {
    expect(wordsOf(merchantUnpaidReasons, 'PAYOUT_UNCONFIRMED')).toBe('Payout confirmation pending')
  })

  test('the words a merchant reads name neither the ledger nor a defect inside JayPay', () => {
    for (const words of Object.values(merchantUnpaidReasons)) {
      expect(words).not.toMatch(/ledger|defect|entry|debit|post/i)
    }
  })

  test('a code a later version adds shows as itself, and no code shows as nothing', () => {
    expect(wordsOf(bankAnswers, 'APPLIED')).toBe('The bank moved the money')
    expect(wordsOf(bankAnswers, 'SOMETHING_NEW')).toBe('SOMETHING_NEW')
    expect(wordsOf(bankAnswers, null)).toBe('')
  })

  test('a member reads what to do about a refused top-up, also for a code a later version adds and for none', () => {
    expect(topUpRefusalAdviceOf('BANK_ERROR')).toBe('Your bank had a problem. Try again later.')
    expect(topUpRefusalAdviceOf('SOMETHING_NEW')).toBe(topUpRefusalAdvice.OTHER)
    for (const none of [null, undefined]) expect(topUpRefusalAdviceOf(none)).toMatch(/^We have no reason from your bank\. /)
    for (const words of Object.values(topUpRefusalAdvice)) expect(words).not.toMatch(/[A-Z]_[A-Z]|saga|void/)
  })

  test('a refusal of the bank adds the words of the bank only when they say more', () => {
    expect(bankRefusalOf('NO_SUCH_ACCOUNT', 'No such account')).toBe('No such account')
    expect(bankRefusalOf('OTHER', 'Closed by court order')).toBe('Another reason. The bank said: Closed by court order')
    expect(bankRefusalOf('NO_SUCH_ACCOUNT', null)).toBe('No such account')
  })
})
