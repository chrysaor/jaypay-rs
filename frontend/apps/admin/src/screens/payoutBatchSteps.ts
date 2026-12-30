import { formatDateTime } from '@jaypay/ui/format'
import type { Tone } from '@jaypay/ui/tones'
import { wordsOf, type Words } from '@jaypay/ui/words'
import type { BatchDetail, BatchSettlement, BatchWork, MerchantWait, OnTheStatement, PayoutBatch } from '../api/payoutBatches'

export type Badge = { label: string; tone?: Tone }

export type Settlement = { read: false } | { read: true; row: BatchSettlement | null }

export type Trouble = {
  tone: 'danger' | 'warn'
  title: string
  why: string
  todo: string
  since: string
  checks: { said: string; holds: boolean }[]
}

export type Step = {
  title: string
  state: 'ok' | 'now' | 'wait' | 'warn' | 'danger'
  note: string
  bar: { done: number; of: number } | null
}

const stages: Record<string, Badge> = {
  HELD: { label: 'Held', tone: 'danger' },
  DRAFT_STOPPED: { label: 'Making stopped', tone: 'danger' },
  DRAFT_DROPPED: { label: 'Making given up', tone: 'off' },
  DRAFT_FILLING: { label: 'Being made', tone: 'warn' },
  MADE: { label: 'Waits for the grant', tone: 'warn' },
  AT_THE_BANK: { label: 'At the bank', tone: 'warn' },
  CONFIRMING: { label: 'Confirming payments', tone: 'warn' },
  CONFIRMED: { label: 'Payments confirmed', tone: 'ok' },
  REFUSED: { label: 'Refused by the bank', tone: 'warn' },
  CANCELLED: { label: 'Cancelled', tone: 'warn' },
  NOT_SENT: { label: 'Not sent', tone: 'warn' },
  RETURNED: { label: 'Returned', tone: 'warn' },
}

export function stageOf(batch: PayoutBatch, settlement: Settlement): Badge & { since: string } {
  const row = settlement.read ? settlement.row : null
  if (batch.stage === 'CONFIRMED' && row !== null) {
    if (row.settledAt !== null) return { label: 'Settled', tone: 'ok', since: row.settledAt }
    if (row.settledPayments > 0) return { label: 'Settling', tone: 'warn', since: batch.since }
  }
  return { ...(stages[batch.stage] ?? { label: batch.stage }), since: batch.since }
}

type Reason = { label: string; tone: Tone; title: string; why: string; todo: string }

const reasons: Record<string, Reason> = {
  PAYOUTS_NOT_RECORDED: {
    label: 'Not all recorded',
    tone: 'warn',
    title: 'Some payouts got no answer from the ledger',
    why: 'money-service has not answered for every payout of this merchant, and no batch is made without one of them.',
    todo: 'Each run asks again by itself. If the reason stays for more than two runs, read the log of money-service.',
  },
  HOLIDAYS_NOT_LISTED: {
    label: 'No holiday list',
    tone: 'danger',
    title: 'The bank holidays of this year are not listed',
    why: 'JayPay does not know which days the banks are open, so it cannot say on which day this merchant is paid.',
    todo: 'A developer releases payment-service with the holidays of the year. Until then no merchant this concerns is paid.',
  },
  ACCOUNT_NOT_REGISTERED: {
    label: 'No payout account',
    tone: 'warn',
    title: 'The merchant has no payout account',
    why: 'No account is designated to send the money to. The bank account the merchant registered for its top-ups is not used in its place.',
    todo: 'A payout account is designated for the merchant. It is paid by itself once that account has waited two banking days.',
  },
  ACCOUNT_NOT_ANSWERED: {
    label: 'Account not read',
    tone: 'warn',
    title: 'The bank account of the merchant could not be read',
    why: 'banking-service did not answer which account the merchant has.',
    todo: 'Each run asks again by itself. If the reason stays for more than two runs, read the log of banking-service.',
  },
  LEDGER_NOT_ANSWERED: {
    label: 'Ledger not answered',
    tone: 'warn',
    title: 'The ledger did not answer about the batch',
    why: 'money-service did not answer, or its answer does not agree with the batch that payment-service keeps.',
    todo: 'Each run asks again by itself. An ERROR in the log of payment-service means that the two do not agree: an operator compares them.',
  },
  BALANCE_NEGATIVE: {
    label: 'Merchant owes money',
    tone: 'warn',
    title: 'The merchant owes more than it earned',
    why: 'Refunds took more than the sales that are to be paid, so there is nothing to send.',
    todo: 'Later sales cover what the merchant owes. Staff have nothing to do.',
  },
  BLOCKED: {
    label: 'Payouts stopped',
    tone: 'warn',
    title: 'A stop of the payouts is in force',
    why: 'Staff or a check of the system stopped the payouts of this merchant or of all merchants.',
    todo: 'A settlement manager lifts a stop of staff on the Payout stop page of the settlement site. A stop of the system ends with a check that passes.',
  },
  OPEN_BATCH: {
    label: 'Earlier batch open',
    tone: 'warn',
    title: 'The bank has not proven how the earlier batch ended',
    why: 'A second transfer before that could pay the merchant twice.',
    todo: 'JayPay keeps asking the bank. If it takes long, an operator asks the bank about the earlier batch.',
  },
  BATCH_BEING_MADE: {
    label: 'Being made',
    tone: 'ok',
    title: 'The batch of this merchant is being made',
    why: 'Nothing is wrong. The next run sends the batch.',
    todo: 'If this stays for more than two runs, look at the job that posts the payments of the batches on the Scheduled jobs page.',
  },
  DRAFT_STOPPED: {
    label: 'Making stopped',
    tone: 'danger',
    title: 'The making of the batch stopped',
    why: 'A payment is not as the ledger recorded it, or the sum is not.',
    todo: 'An operator compares the payment with the ledger and has the cause put right. The operator then opens this merchant under Batches and has it checked again.',
  },
  HELD_BY_EVIDENCE: {
    label: 'Earlier batch held',
    tone: 'danger',
    title: 'An earlier batch of this merchant is held',
    why: 'What the bank said about the earlier batch does not agree, or a payment of it is not as the ledger recorded it. Nothing more is sent to this merchant.',
    todo: 'An operator opens the held batch under Batches. It says what keeps it and what can be done.',
  },
  LAST_BATCH_UNFINISHED: {
    label: 'Earlier batch unfinished',
    tone: 'warn',
    title: 'The payments of the earlier batch are still being written',
    why: 'The ledger has to finish each payment of the earlier batch first.',
    todo: 'It goes on by itself. If it stays for more than two runs, look at the job that posts the payments of the batches on the Scheduled jobs page.',
  },
  OF_ANOTHER_INCARNATION: {
    label: 'Ledger was restored',
    tone: 'danger',
    title: 'The earlier batch is from before the ledger was restored',
    why: 'The ledger cannot tell from its own records what the bank did with that batch.',
    todo: 'An operator reconciles the earlier batch with the bank before anything else is sent.',
  },
  TOO_MANY_PAYMENTS: {
    label: 'Too many payments',
    tone: 'danger',
    title: 'The merchant has more payments than one batch may hold',
    why: 'A batch holds at most 10,000 payments, and JayPay does not split one.',
    todo: 'There is no action for this yet. Tell a developer: each later payment adds one more.',
  },
  NEW_ACCOUNT_NEEDED: {
    label: 'New account needed',
    tone: 'warn',
    title: 'The merchant has to change its payout account',
    why: 'The bank refused the account that JayPay last sent to, or sent the money back from it. Money that came back leaves again only to another account.',
    todo: 'The merchant changes its payout account. The next batch goes to it by itself once that account has waited two banking days.',
  },
  RETURN_NOT_ON_THE_STATEMENT: {
    label: 'Return not on a statement',
    tone: 'warn',
    title: 'No bank statement shows yet that the money came back',
    why: 'The bank sent a batch of this merchant back. JayPay sends that money again only after one line of a bank statement agrees with the return.',
    todo: 'It goes on by itself once the statement of that day is taken. If the line was changed by the bank or does not agree, an operator looks at the returned batch under Batches and at the cash differences.',
  },
  OWES_MORE: {
    label: 'Merchant owes more',
    tone: 'warn',
    title: 'The merchant owes more than would be sent',
    why: 'What the merchant owes grew above the amount of the batch.',
    todo: 'Later sales bring the amount above it. Staff have nothing to do.',
  },
  LIMIT_NOT_APPROVED: {
    label: 'Waits for a limit',
    tone: 'warn',
    title: 'No largest amount of a batch is approved',
    why: 'Nothing is sent until two people have approved how large one batch may be.',
    todo: 'One admin asks for the limit and another approves it.',
  },
  OVER_THE_MAXIMUM: {
    label: 'Over the limit',
    tone: 'warn',
    title: 'The amount is over the largest that one batch may send',
    why: 'JayPay does not split a batch. New payments are added while it waits, so the amount grows.',
    todo: 'Two people approve a larger batch: one asks for the limit and another approves it.',
  },
  DAY_PASSED: {
    label: 'Day passed',
    tone: 'off',
    title: 'The day of the batch ended before it was made',
    why: 'A batch is made for its own day only.',
    todo: 'The next run makes a new batch with the same payments.',
  },
}

export function reasonOf(code: string): Reason {
  return (
    reasons[code] ?? {
      label: code,
      tone: 'warn',
      title: `The merchant waits for a reason this page does not know: ${code}`,
      why: 'A newer version of the service answered it.',
      todo: 'Refresh the page. If it stays, look the reason up in the runbook of the payouts.',
    }
  )
}

export function troubleOfWait(wait: MerchantWait): Trouble {
  const { tone, title, why, todo } = reasonOf(wait.reason)
  return { tone: tone === 'danger' ? 'danger' : 'warn', title, why, todo, since: wait.since, checks: [] }
}

const told: Words = {
  MOVEMENT: 'that the money moved',
  REFUSAL: 'that the bank refused the transfer',
  CANCELLATION: 'that the transfer was cancelled',
  NOT_SENT: 'that the batch never went to the bank',
  RETURN: 'that the money came back',
  HOLD: 'that its answers contradict each other',
}

const heldWhy: Words = {
  TOLD_BY_BANKING: 'banking-service has answers of the bank that contradict each other or are no longer proven.',
  ANOTHER_OUTCOME: 'The bank told of two different ends of the same transfer.',
  NUMBER_OF_ANOTHER_EVIDENCE: 'The bank gave a transaction number that belongs to another transfer.',
  PAYOUTS_DO_NOT_MATCH: 'A payment of the batch, or their sum, is not as the ledger recorded it.',
}

export function stoppedAt(payment: string | null) {
  return payment === null ? 'The sum of the payments is not that of the batch.' : `Payment ${payment} is not as the ledger recorded it.`
}

function matched(statement: OnTheStatement[] | null) {
  return statement !== null && statement.length > 0 && statement.every(({ state }) => state === 'MATCHED')
}

export function isStopped({ draft, work }: PayoutBatch) {
  return draft.stoppedAt !== null || work.some(({ state }) => state === 'STOPPED')
}

function whatEndsTheHold(batch: PayoutBatch) {
  const stopped = isStopped(batch)
  if (batch.held?.reason !== 'PAYOUTS_DO_NOT_MATCH') {
    const beside = stopped ? ' A record of its payments stopped too and can be checked again below. The check leaves this hold as it is.' : ''
    return `An operator reconciles the batch with the bank and then asks below to release the hold, and another staff member approves it. Nothing is sent at once: the payments that are left go into the batch of the next payout day.${beside}`
  }
  return stopped
    ? 'An operator compares it with the ledger, has the cause put right and then has it checked again below. The hold ends once every payment is as recorded.'
    : 'The payments are being checked again from the first one. The hold ends by itself once every payment is as recorded.'
}

export function troubleOf({ batch, statement }: BatchDetail): Trouble | null {
  if (batch.held !== null) {
    const { reason, toldKind, toldNumber, since } = batch.held
    const also = toldKind === null ? '' : ` JayPay was told ${wordsOf(told, toldKind)}${toldNumber === null ? '' : `, bank number ${toldNumber}`}.`
    return {
      tone: 'danger',
      title: 'The batch is held, and this merchant gets no other payout',
      why: `${wordsOf(heldWhy, reason)}${also}`,
      todo: whatEndsTheHold(batch),
      since,
      checks: [
        { said: 'The bank proved how the transfer ended', holds: batch.closedAs !== null },
        { said: 'The bank statement agrees', holds: matched(statement) },
        { said: 'No record of a payment stopped', holds: batch.work.every(({ state }) => state !== 'STOPPED') },
      ],
    }
  }
  if (batch.stage === 'DRAFT_STOPPED') {
    return {
      tone: 'danger',
      title: 'The making of the batch stopped, and nothing was sent',
      why: stoppedAt(batch.draft.stoppedAtPayment),
      todo: 'An operator compares it with the ledger, has the cause put right and then has it checked again below.',
      since: batch.since,
      checks: [],
    }
  }
  if (batch.stage === 'RETURNED' && !batch.takenAgain) {
    const waits = batch.merchantWaitsFor === null ? '' : ` Now: ${reasonOf(batch.merchantWaitsFor).title}.`
    return {
      tone: 'warn',
      title: 'The bank sent the whole amount back',
      why: `The money is with JayPay again. It goes into the batch of a later payout day by itself, and no person approves it, once both of these hold and the payout account of the merchant is another one than the money came back from.${waits}`,
      todo: 'The merchant changes its payout account, unless it already did. Staff act only when the statement does not agree or the batch is held.',
      since: batch.since,
      checks: [
        { said: 'One line of a bank statement agrees with the return', holds: onTheStatement(statement, 'RETURN').state === 'ok' },
        { said: 'Every payment is taken back in the ledger', holds: batch.work.some(({ kind, state }) => kind === 'REVERSAL' && state === 'DONE') },
      ],
    }
  }
  return null
}

function count(payments: number) {
  return `${payments.toLocaleString('en-US')} payment${payments === 1 ? '' : 's'}`
}

function step(title: string, state: Step['state'], note: string, bar: Step['bar'] = null): Step {
  return { title, state, note, bar }
}

function making({ draft, madeAt, payments, stage }: PayoutBatch): Step {
  const title = 'Make the batch'
  if (madeAt !== null) return step(title, 'ok', formatDateTime(madeAt))
  if (draft.stoppedAt !== null) return step(title, 'danger', `Stopped ${formatDateTime(draft.stoppedAt)}. ${stoppedAt(draft.stoppedAtPayment)}`)
  if (draft.droppedAt !== null) {
    const why = draft.droppedBecause === null ? '' : ` ${reasonOf(draft.droppedBecause).title}.`
    return step(title, 'warn', `Given up ${formatDateTime(draft.droppedAt)}.${why} The payments go into a later batch.`)
  }
  const bar = { done: draft.payments, of: payments }
  return step(title, stage === 'DRAFT_FILLING' ? 'now' : 'wait', `${draft.payments.toLocaleString('en-US')} of ${count(payments)}`, bar)
}

function granting({ madeAt, grantedAt, closedAs }: PayoutBatch): Step {
  const title = 'Permit the transfer'
  if (grantedAt !== null) return step(title, 'ok', formatDateTime(grantedAt))
  return madeAt === null || closedAs !== null ? step(title, 'wait', 'Not yet') : step(title, 'now', 'Waits for the grant of the ledger')
}

function sending({ grantedAt, closedAt, closedAs, transactionNumber, ofTheAccount, held }: PayoutBatch): Step {
  const title = 'Transfer at the bank'
  const number = transactionNumber === null ? '' : `, bank number ${transactionNumber}`
  switch (closedAs) {
    case null:
      if (grantedAt === null) return step(title, 'wait', 'Not yet')
      return held === null
        ? step(title, 'now', 'The bank has not proven how the transfer ended')
        : step(title, 'danger', 'It is not proven how the transfer ended')
    case 'MOVED':
      return step(title, 'ok', `${formatDateTime(closedAt)}${number}`)
    case 'REFUSED':
      return step(
        title,
        'warn',
        `The bank refused it ${formatDateTime(closedAt)}${number}. No money moved.${ofTheAccount === true ? ' The account was the reason, so the merchant has to change its payout account.' : ''}`,
      )
    case 'CANCELLED':
      return step(title, 'warn', `Cancelled ${formatDateTime(closedAt)}${number}. No money moved.`)
    case 'NOT_SENT':
      return step(title, 'warn', `Closed ${formatDateTime(closedAt)} before it went to the bank. No money moved.`)
    default:
      return step(title, 'warn', `${closedAs} ${formatDateTime(closedAt)}${number}`)
  }
}

function workStep(title: string, work: BatchWork | undefined, of: number, done: string): Step {
  if (work === undefined) return step(title, 'wait', 'Not yet')
  if (work.doneAt !== null) return step(title, 'ok', `${count(work.payments)} ${done} ${formatDateTime(work.doneAt)}`)
  const bar = { done: work.payments, of }
  const far = `${work.payments.toLocaleString('en-US')} of ${count(of)}`
  if (work.stoppedAt !== null) return step(title, 'danger', `Stopped at ${far}. ${stoppedAt(work.stoppedAtPayment)}`, bar)
  return step(title, 'now', far, bar)
}

function eachPayment(batch: PayoutBatch): Step {
  const of = (kind: string) => batch.work.find((work) => work.kind === kind)
  return batch.closedAs !== null && ['REFUSED', 'CANCELLED', 'NOT_SENT'].includes(batch.closedAs)
    ? workStep('Release each payment', of('RELEASE'), batch.payments, 'released for a later batch')
    : workStep('Confirm each payment', of('CONFIRMATION'), batch.payments, 'confirmed')
}

function settling(batch: PayoutBatch, settlement: Settlement): Step {
  const title = 'Settle the payments'
  if (!settlement.read) return step(title, 'wait', 'Could not be read: payment-service did not answer')
  if (batch.closedAs !== null && batch.closedAs !== 'MOVED') return step(title, 'wait', 'Nothing to settle: no money moved')
  const { row } = settlement
  if (row === null) return step(title, 'wait', batch.madeAt === null ? 'Not yet' : 'payment-service does not know this batch yet')
  if (row.settledAt !== null) return step(title, 'ok', `${count(row.settledPayments)} settled ${formatDateTime(row.settledAt)}`)
  const far = `${row.settledPayments.toLocaleString('en-US')} of ${count(row.payments)}`
  const bar = row.settledPayments > 0 ? { done: row.settledPayments, of: row.payments } : null
  if (batch.held !== null) return step(title, 'wait', `${far}. It does not go on while the batch is held`, bar)
  if (batch.returnedAt !== null) return step(title, 'warn', `${far}. The others stay unsettled, because the money came back`, bar)
  return batch.stage === 'CONFIRMED' ? step(title, 'now', `${far}. The next run goes on`, bar) : step(title, 'wait', 'Not yet')
}

const statementNotes: Record<string, { state: Step['state']; note: string }> = {
  CHANGED_AFTER_THE_MATCH: { state: 'danger', note: 'It agreed, and the bank changed or withdrew the line later' },
  AMBIGUOUS: { state: 'danger', note: 'It is not clear which line of the statement belongs to it' },
  AMOUNT_MISMATCH: { state: 'danger', note: 'The amount on the statement is another' },
  SOURCE_INCOMPLETE: { state: 'warn', note: 'The statement of that day is not complete' },
  LINE_WITHOUT_AN_ENTRY: { state: 'danger', note: 'The statement has a line, and the ledger has no entry for it' },
  NOT_YET: { state: 'wait', note: 'No line of a statement yet' },
}

function onTheStatement(statement: OnTheStatement[] | null, of: string): { state: Step['state']; note: string } {
  if (statement === null) return { state: 'wait', note: 'The comparison with the statements has not started' }
  const seen = statement.find((row) => row.step === of)
  if (seen === undefined) return { state: 'wait', note: 'Not yet' }
  if (seen.state === 'MATCHED') return { state: 'ok', note: `Agrees with one line of the statement${seen.day === null ? '' : ` of ${seen.day}`}` }
  return statementNotes[seen.state] ?? { state: 'warn', note: seen.state }
}

export function stepsOf({ batch, statement }: BatchDetail, settlement: Settlement): Step[] {
  const moved = onTheStatement(statement, 'MOVEMENT')
  const steps = [
    step('Record the payments in the ledger', 'ok', count(batch.payments)),
    making(batch),
    granting(batch),
    sending(batch),
    eachPayment(batch),
    settling(batch, settlement),
    step('Compare with the bank statement', moved.state, moved.note),
  ]
  if (batch.returnedAt === null) return steps
  const line = onTheStatement(statement, 'RETURN')
  const reversal = workStep('', batch.work.find((work) => work.kind === 'REVERSAL'), batch.payments, 'taken back')
  const number = batch.returnNumber === null ? '' : `, bank number ${batch.returnNumber}`
  const taken = batch.takenAgain ? '. A later batch took its payments' : ''
  const state = [reversal.state, line.state].includes('danger') ? 'danger' : batch.takenAgain ? 'ok' : 'warn'
  return [
    ...steps,
    step('Money that came back', state, `${formatDateTime(batch.returnedAt)}${number}. ${reversal.note}. Statement: ${line.note}${taken}`, reversal.bar),
  ]
}

const unmet: Words = {
  OUTCOME_NOT_PROVEN:
    'The bank has not proven how the transfer ended. When it never does, an operator asks the bank to cancel the transfer, and once the bank confirms that it does not pay it the batch can be closed as cancelled.',
  MOVEMENT_NOT_ON_THE_STATEMENT: 'The transfer does not agree with one line of a bank statement, or the bank changed or withdrew that line.',
  RETURN_NOT_ON_THE_STATEMENT:
    'The money that came back does not agree with one line of a bank statement, or the bank changed or withdrew that line.',
  STATEMENT_NOT_COMPLETE:
    'Not every bank statement from the day of the grant to the second banking day after the last hold has been compared, so a line of this transfer could still come.',
  BANK_HOLIDAYS_NOT_LISTED:
    'The bank holidays after the last hold are not listed in this release, so the last statement to wait for is not known. A release that lists them is needed.',
  RETURN_NOT_PROVEN:
    'The bank sent money of this transfer back, and the ledger has not booked it as one return of the whole amount, or more came back than that return. The holds stay until the bank service proves the return. A return of a part or a second return cannot be finished here yet.',
  REQUEST_ON_THE_STATEMENT: 'A bank statement has a line of this transfer, although the bank said that no money moved.',
  PAYMENTS_STOPPED: 'A record of the payments of this batch stopped. Have it checked again first.',
}

export function unmetOf(code: string, statementsThrough: string | null) {
  if (code === 'STATEMENT_NOT_COMPLETE' && statementsThrough !== null)
    return `Not every bank statement from the day of the grant through ${statementsThrough} has been compared. That day is the second banking day after the later of the grant and the last hold, and a line of this transfer could come until then.`
  return wordsOf(unmet, code)
}

const holdEnds: Record<string, Badge> = {
  RELEASED: { label: 'Released', tone: 'ok' },
  CHECKED_AGAIN: { label: 'Ended by a check', tone: 'ok' },
  TAKEN_OVER_BY_THE_BANK: { label: 'Became a hold of the bank', tone: 'off' },
}

export function holdEndOf(endedBecause: string | null): Badge {
  return endedBecause === null ? { label: 'Open', tone: 'danger' } : (holdEnds[endedBecause] ?? { label: endedBecause })
}

export function heldWhyOf(reason: string) {
  return wordsOf(heldWhy, reason)
}

export function toldOf(kind: string) {
  return wordsOf(told, kind)
}

const outcomes: Record<string, Badge> = {
  CHECKING: { label: 'Being checked', tone: 'warn' },
  PASSED: { label: 'All as recorded', tone: 'ok' },
  STOPPED_AGAIN: { label: 'Stopped again', tone: 'danger' },
  DROPPED: { label: 'Making given up', tone: 'off' },
}

export function outcomeOf(outcome: string): Badge {
  return outcomes[outcome] ?? { label: outcome }
}

const checked: Words = {
  DRAFT: 'The making of the batch',
  CONFIRMATION: 'The confirmation of the payments',
  REVERSAL: 'The taking back of the payments',
  RELEASE: 'The release of the payments',
}

export function checkedOf(kind: string) {
  return wordsOf(checked, kind)
}

const paymentStates: Record<string, Badge> = {
  WAITING: { label: 'Waits', tone: 'off' },
  CONFIRMED: { label: 'Confirmed', tone: 'ok' },
  RETURNED: { label: 'Taken back', tone: 'warn' },
  RELEASED: { label: 'Released', tone: 'warn' },
}

export function paymentStateOf(state: string): Badge {
  return paymentStates[state] ?? { label: state }
}
