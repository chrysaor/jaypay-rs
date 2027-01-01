import { fakeServer, type ReceivedRequest, type Reply } from '@jaypay/api/testing'
import { screen, within } from '@testing-library/react'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { describe, expect, test } from 'vitest'
import type { BatchSettlement, BatchWork, HoldKept, HoldRelease, OnTheStatement, PayoutBatch, RecheckKept } from '../api/payoutBatches'
import { region, renderApp, signedInAs, type TestRole } from '../test/render'
import { reasonOf } from './payoutBatchSteps'

const page = '/payout-batches'
const listRoute = 'GET /api/money/ledger/payout-progress/batches'
const waitsRoute = 'GET /api/payment/payment/payout-progress/waits'
const settledRoute = 'GET /api/payment/payment/payout-progress/batches'
const id = '01942f3a-0000-7000-8000-000000000001'

const work = (kind: string, more: Partial<BatchWork> = {}): BatchWork => ({
  kind,
  state: 'DONE',
  payments: 1204,
  amount: 48_160_000,
  queuedAt: '2027-01-05T00:03:00Z',
  servedAt: '2027-01-05T00:04:00Z',
  doneAt: '2027-01-05T00:04:00Z',
  stoppedAt: null,
  stoppedBecause: null,
  stoppedAtPayment: null,
  ...more,
})

const batch: PayoutBatch = {
  batchId: id,
  merchantId: '2071',
  payoutDay: '2027-01-05',
  payments: 1204,
  amount: 48_160_000,
  stage: 'CONFIRMED',
  since: '2027-01-05T00:04:00Z',
  stuck: false,
  takenAgain: false,
  merchantWaitsFor: null,
  draft: {
    payments: 1204,
    amount: 48_160_000,
    queuedAt: '2027-01-05T00:00:00Z',
    droppedAt: null,
    droppedBecause: null,
    stoppedAt: null,
    stoppedBecause: null,
    stoppedAtPayment: null,
  },
  madeAt: '2027-01-05T00:01:00Z',
  grantedAt: '2027-01-05T00:02:00Z',
  closedAt: '2027-01-05T00:03:00Z',
  closedAs: 'MOVED',
  ofTheAccount: null,
  transactionNumber: '90117',
  returnNumber: null,
  returnedAt: null,
  held: null,
  work: [work('CONFIRMATION')],
}

const filling: PayoutBatch = {
  ...batch,
  stage: 'DRAFT_FILLING',
  since: '2027-01-05T00:00:00Z',
  draft: { ...batch.draft, payments: 1000 },
  madeAt: null,
  grantedAt: null,
  closedAt: null,
  closedAs: null,
  transactionNumber: null,
  work: [],
}

const settled: BatchSettlement = {
  batchId: id,
  payments: 1204,
  linkedPayments: 1204,
  linkedAt: '2027-01-05T00:01:30Z',
  outcome: 'MOVED',
  settledPayments: 1204,
  settledAt: '2027-01-05T00:05:00Z',
}

const wait = {
  merchantId: '4405',
  reason: 'OVER_THE_MAXIMUM',
  since: '2027-01-05T00:01:00Z',
  amount: 152_000_000,
  waitsFor: null as string | null,
  notedAt: '2027-01-05T00:06:00Z',
  stuck: true,
}

const stopped: PayoutBatch = {
  ...batch,
  stage: 'HELD',
  stuck: true,
  held: { number: 1, since: '2027-01-05T00:04:00Z', reason: 'PAYOUTS_DO_NOT_MATCH', toldKind: 'MOVEMENT', toldNumber: '90117' },
  work: [
    work('CONFIRMATION', {
      state: 'STOPPED',
      payments: 500,
      doneAt: null,
      stoppedAt: '2027-01-05T00:04:00Z',
      stoppedBecause: 'PAYMENT_DIFFERS',
      stoppedAtPayment: '701',
    }),
  ],
}

const stoppedDraft: PayoutBatch = {
  ...filling,
  stage: 'DRAFT_STOPPED',
  stuck: true,
  draft: { ...filling.draft, stoppedAt: '2027-01-05T00:01:00Z', stoppedBecause: 'TOTAL_DIFFERS' },
}

const recheck: RecheckKept = {
  recheckId: 7,
  kind: 'CONFIRMATION',
  requestKey: 'again-7',
  staff: 'kim',
  reasonCode: 'SYSTEM_FAULT',
  reason: 'The entry was put right',
  reference: 'INC-12',
  askedAt: '2027-01-05T01:00:00Z',
  stoppedAt: '2027-01-05T00:04:00Z',
  stoppedBecause: 'PAYMENT_DIFFERS',
  stoppedAtPayment: '701',
  payments: 500,
  amount: 20_000_000,
  outcome: 'CHECKING',
  heldSince: null,
  holdEndedAt: null,
}

const recheckRoute = `POST /api/money/ledger/payout-progress/batches/${id}/recheck`

async function asksForTheCheck(user: ReturnType<typeof renderApp>) {
  await user.click(await screen.findByRole('button', { name: 'Check again' }))
  await user.type(screen.getByRole('textbox', { name: /^Reason for/ }), 'The entry was put right')
  await user.click(screen.getByRole('button', { name: 'Start the check' }))
}

const matched: OnTheStatement[] = [{ step: 'MOVEMENT', state: 'MATCHED', day: '2027-01-05' }]

type Shown = {
  role?: TestRole
  rechecks?: RecheckKept[]
  release?: HoldRelease | null
  holds?: HoldKept[]
  nextRechecks?: number
  batches?: PayoutBatch[]
  waits?: object[]
  settlements?: BatchSettlement[]
  statement?: OnTheStatement[] | null
  nextBatches?: string
  nextWaits?: string
}

function routesOf({ role = 'VIEWER', release = null, holds = [], rechecks = [], nextRechecks, batches = [], waits = [], settlements = [], statement = null, nextBatches, nextWaits }: Shown) {
  const routes: Record<string, Reply> = {
    ...signedInAs(role),
    [listRoute]: { body: { batches, nextAfter: nextBatches ?? null } },
    [waitsRoute]: { body: { waits, nextAfter: nextWaits ?? null } },
    [settledRoute]: { body: { batches: settlements } },
  }
  for (const shown of batches) {
    routes[`${listRoute}/${shown.batchId}`] = { body: { batch: shown, statement, release } }
    routes[`${listRoute}/${shown.batchId}/holds`] = { body: { holds, nextBefore: null } }
    routes[`${listRoute}/${shown.batchId}/rechecks`] = { body: { rechecks, nextBefore: nextRechecks ?? null } }
  }
  return routes
}

function serve(routes: Record<string, Reply>) {
  return fakeServer((request) => routes[`${request.method} ${request.url.split('?')[0] ?? ''}`] ?? { status: 404 })
}

function askedOf(received: ReceivedRequest[], route: string) {
  return received.filter((request) => `${request.method} ${request.url.split('?')[0] ?? ''}` === route).map((request) => request.url.split('?')[1] ?? '')
}

async function steps() {
  const listed = await screen.findByRole('list', { name: 'Steps of this batch' })
  return within(listed)
    .getAllByRole('listitem')
    .map((item) => ({ state: item.className.replace('step step-', ''), text: item.textContent }))
}

const statesOf = (shown: { state: string }[]) => shown.map(({ state }) => state).join(' ')

describe('the payout batches', () => {
  test('is on the menu and lists the batches and the merchants that wait without one', async () => {
    serve(routesOf({ batches: [batch], waits: [wait], settlements: [settled] }))
    const user = renderApp('/account')
    await user.click(await screen.findByRole('link', { name: 'Payout batches' }))

    const batches = await region('Batches')
    const row = (await batches.findByRole('link', { name: '2071' })).closest('tr')
    expect(await batches.findByText('Settled')).toBeInTheDocument()
    expect(row).toHaveTextContent('2027-01-05')
    expect(row).toHaveTextContent('1,204')
    expect(row).toHaveTextContent('₩48,160,000')
    expect(row).toHaveTextContent('Jan 5, 2027')
    const waiting = await region('Merchants that wait without a batch')
    const waits = (await waiting.findByRole('link', { name: '4405' })).closest('tr')
    expect(waits).toHaveTextContent('₩152,000,000')
    expect(waits).toHaveTextContent('Over the limit')
  })

  test('shows the seven steps of a batch that is settled and agrees with the statement', async () => {
    serve(routesOf({ batches: [batch], settlements: [settled], statement: matched }))
    renderApp(`${page}?batch=${id}`)

    await screen.findByText(/1,204 payments settled/)
    const shown = await steps()
    expect(statesOf(shown)).toBe('ok ok ok ok ok ok ok')
    expect(shown[3]?.text).toContain('bank number 90117')
    expect(shown[6]?.text).toContain('Agrees with one line of the statement of 2027-01-05')
    expect(screen.queryByRole('note')).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: /hold|again|release/i })).not.toBeInTheDocument()
  })

  test('shows how far the confirmation of each payment is', async () => {
    const confirming = { ...batch, stage: 'CONFIRMING', work: [work('CONFIRMATION', { state: 'WAITING', payments: 500, doneAt: null })] }
    serve(routesOf({ batches: [confirming], settlements: [{ ...settled, settledPayments: 0, settledAt: null }] }))
    renderApp(`${page}?batch=${id}`)

    const bar = await screen.findByRole('progressbar', { name: 'Confirm each payment' })
    expect(bar).toHaveAttribute('value', '500')
    expect(bar).toHaveAttribute('max', '1204')
    const shown = await steps()
    expect(statesOf(shown)).toBe('ok ok ok ok now wait wait')
    expect(shown[4]?.text).toContain('500 of 1,204 payments')
    expect(shown[6]?.text).toContain('has not started')
  })

  test.each<[string, PayoutBatch, string]>([
    ['is being made', filling, 'ok now wait wait wait wait wait'],
    ['waits for the grant', { ...filling, stage: 'MADE', madeAt: batch.madeAt }, 'ok ok now wait wait wait wait'],
    ['is at the bank', { ...filling, stage: 'AT_THE_BANK', madeAt: batch.madeAt, grantedAt: batch.grantedAt }, 'ok ok ok now wait wait wait'],
    ['was given up', { ...filling, stage: 'DRAFT_DROPPED', draft: { ...batch.draft, droppedAt: batch.closedAt, droppedBecause: 'DAY_PASSED' } }, 'ok warn wait wait wait wait wait'],
    ['was refused', { ...batch, stage: 'REFUSED', closedAs: 'REFUSED', ofTheAccount: true, work: [work('RELEASE')] }, 'ok ok ok warn ok wait wait'],
    ['was not sent', { ...batch, stage: 'NOT_SENT', closedAs: 'NOT_SENT', grantedAt: null, transactionNumber: null, work: [work('RELEASE')] }, 'ok ok wait warn ok wait wait'],
  ])('shows the steps of a batch that %s', async (_, shownBatch, states) => {
    serve(routesOf({ batches: [shownBatch] }))
    renderApp(`${page}?batch=${id}`)
    expect(statesOf(await steps())).toBe(states)
    expect(screen.queryByRole('note')).not.toBeInTheDocument()
  })

  test('says first of a held batch why, since when, what is proven and who does what, and offers a viewer no action', async () => {
    const held = {
      ...batch,
      stage: 'HELD',
      stuck: true,
      since: '2027-01-05T00:04:00Z',
      held: { number: 1, since: '2027-01-05T00:04:00Z', reason: 'ANOTHER_OUTCOME', toldKind: 'REFUSAL', toldNumber: '90118' },
    }
    serve(routesOf({ batches: [held], settlements: [{ ...settled, settledPayments: 0, settledAt: null }], statement: matched }))
    renderApp(`${page}?batch=${id}`)

    const note = await screen.findByRole('note', { name: 'What keeps this payout' })
    expect(note).toHaveTextContent('this merchant gets no other payout')
    expect(note).toHaveTextContent('two different ends of the same transfer')
    expect(note).toHaveTextContent('that the bank refused the transfer, bank number 90118')
    expect(note).toHaveTextContent('Since Jan 5, 2027')
    expect(within(note).getAllByRole('listitem').map((item) => item.textContent)).toEqual([
      'The bank proved how the transfer ended: yes',
      'The bank statement agrees: yes',
      'No record of a payment stopped: yes',
    ])
    expect(note).toHaveTextContent('asks below to release the hold, and another staff member approves it. Nothing is sent at once')
    const card = await region('Merchant 2071')
    expect(card.queryByRole('button')).not.toBeInTheDocument()
    expect((await steps())[5]?.text).toContain('does not go on while the batch is held')
  })

  test('adds a step for the money that came back and says what it waits for before it leaves again', async () => {
    const returned = {
      ...batch,
      stage: 'RETURNED',
      stuck: true,
      since: '2027-01-05T06:40:00Z',
      returnedAt: '2027-01-05T06:40:00Z',
      returnNumber: '90166',
      merchantWaitsFor: 'RETURN_NOT_ON_THE_STATEMENT',
      work: [work('CONFIRMATION'), work('REVERSAL')],
    }
    serve(routesOf({ batches: [returned], settlements: [settled], statement: [...matched, { step: 'RETURN', state: 'NOT_YET', day: null }] }))
    renderApp(`${page}?batch=${id}`)

    const note = await screen.findByRole('note')
    expect(note).toHaveTextContent('goes into the batch of a later payout day by itself, and no person approves it')
    expect(note).toHaveTextContent('Now: No bank statement shows yet that the money came back')
    expect(note).toHaveTextContent('One line of a bank statement agrees with the return')
    const shown = await steps()
    expect(shown).toHaveLength(8)
    expect(shown[7]?.state).toBe('warn')
    expect(shown[7]?.text).toContain('bank number 90166')
    expect(shown[7]?.text).toContain('1,204 payments taken back')
    expect(shown[7]?.text).toContain('No line of a statement yet')
  })

  test('shows no trouble for a returned batch whose payments a later batch took', async () => {
    const taken = {
      ...batch,
      stage: 'RETURNED',
      takenAgain: true,
      since: '2027-01-05T06:40:00Z',
      returnedAt: '2027-01-05T06:40:00Z',
      returnNumber: '90166',
      work: [work('CONFIRMATION'), work('REVERSAL')],
    }
    serve(routesOf({ batches: [taken], settlements: [settled], statement: [...matched, { step: 'RETURN', state: 'MATCHED', day: '2027-01-05' }] }))
    renderApp(`${page}?batch=${id}`)

    const shown = await steps()
    expect(shown[7]?.state).toBe('ok')
    expect(shown[7]?.text).toContain('A later batch took its payments')
    expect(screen.queryByRole('note')).not.toBeInTheDocument()
  })

  test('shows the steps of the ledger while payment-service does not answer, and says which part was not read', async () => {
    serve({ ...routesOf({ batches: [batch], statement: matched }), [settledRoute]: { status: 503 }, [waitsRoute]: { status: 503 } })
    renderApp(`${page}?batch=${id}`)

    expect(await screen.findByText(/it is not known which merchants wait/)).toBeInTheDocument()
    expect(await screen.findByText(/How far the settlement is could not be read/)).toBeInTheDocument()
    const shown = await steps()
    expect(shown[5]).toEqual({ state: 'wait', text: expect.stringContaining('Could not be read') as string })
    expect(statesOf(shown)).toBe('ok ok ok ok ok wait ok')
    expect((await region('Batches')).getByText('Payments confirmed')).toBeInTheDocument()
  })

  test('shows the merchants that wait while money-service does not answer', async () => {
    serve({ ...routesOf({ waits: [wait] }), [listRoute]: { status: 503 } })
    renderApp(page)
    expect(await screen.findByText(/nothing is known about the batches/)).toBeInTheDocument()
    expect(await screen.findByRole('link', { name: '4405' })).toBeInTheDocument()
    expect(screen.queryByText('No batch has been made yet.')).not.toBeInTheDocument()
  })

  test('says of a merchant without a batch what it waits for and who has to act, and leads to the earlier batch', async () => {
    serve(routesOf({ batches: [batch], waits: [{ ...wait, reason: 'LAST_BATCH_UNFINISHED', waitsFor: id }], settlements: [settled] }))
    const user = renderApp(page)
    await user.click(await screen.findByRole('link', { name: '4405' }))

    const note = await screen.findByRole('note')
    expect(note).toHaveTextContent('The payments of the earlier batch are still being written')
    expect(note).toHaveTextContent('What to do:')
    await user.click(screen.getByRole('link', { name: 'See the earlier batch' }))
    expect(await steps()).toHaveLength(7)
  })

  test.each(['OVER_THE_MAXIMUM', 'LIMIT_NOT_APPROVED'])('leads from a merchant that waits with %s to its payout limit', async (reason) => {
    serve(routesOf({ waits: [{ ...wait, reason }] }))
    const user = renderApp(page)
    const inTheList = await screen.findByRole('link', { name: 'Payout limit of merchant 4405' })
    expect(inTheList).toHaveAttribute('href', 'http://localhost:8097/payout-limits?merchant=4405')
    await user.click(screen.getByRole('link', { name: '4405' }))
    expect(await screen.findByRole('note')).toHaveTextContent('Payout limits page of the settlement site')
    expect(screen.getAllByRole('link', { name: 'Payout limit of merchant 4405' })).toHaveLength(2)
  })

  test('leads from no other reason to a payout limit', async () => {
    serve(routesOf({ waits: [{ ...wait, reason: 'BLOCKED' }] }))
    renderApp(`${page}?merchant=4405`)
    expect(await screen.findByRole('note')).toBeInTheDocument()
    expect(screen.queryByRole('link', { name: /Payout limit/ })).not.toBeInTheDocument()
  })

  test('shows a reason, a stage, a hold and a state this version does not know as they are', async () => {
    const later = {
      ...batch,
      stage: 'A_STAGE_OF_LATER',
      closedAs: 'AN_END_OF_LATER',
      held: { number: 1, since: batch.since, reason: 'A_HOLD_OF_LATER', toldKind: 'A_KIND_OF_LATER', toldNumber: null },
    }
    serve(routesOf({ batches: [later], waits: [{ ...wait, reason: 'A_REASON_OF_LATER' }], statement: [{ step: 'MOVEMENT', state: 'A_STATE_OF_LATER', day: null }] }))
    const user = renderApp(`${page}?batch=${id}`)
    expect(await screen.findByText('A_STAGE_OF_LATER')).toBeInTheDocument()
    expect(await screen.findByRole('note')).toHaveTextContent('A_HOLD_OF_LATER')
    expect((await steps())[6]?.text).toContain('A_STATE_OF_LATER')
    await user.click(await screen.findByRole('link', { name: '4405' }))
    expect(await screen.findByRole('note')).toHaveTextContent('a reason this page does not know: A_REASON_OF_LATER')
  })

  test('reads the stuck ones alone and starts from the first page then', async () => {
    const received = serve(routesOf({ batches: [batch], waits: [wait], nextBatches: 'b-next', nextWaits: 'w-next' }))
    const user = renderApp(page)
    await user.click(await screen.findByRole('button', { name: 'Older' }))
    await user.click(await screen.findByRole('button', { name: 'Next' }))
    expect(askedOf(received, listRoute)).toContain('size=20&after=b-next')
    expect(askedOf(received, waitsRoute)).toContain('size=20&after=w-next')

    await user.click(screen.getByRole('button', { name: 'Stuck only' }))
    expect(screen.getByRole('button', { name: 'Stuck only' })).toHaveAttribute('aria-pressed', 'true')
    expect(askedOf(received, listRoute).at(-1)).toBe('stuck=true&size=20')
    expect(askedOf(received, waitsRoute).at(-1)).toBe('stuck=true&size=20')
  })

  test('lists the payments of a batch in pages', async () => {
    const paymentsRoute = `${listRoute}/${id}/payments`
    const received = serve({
      ...routesOf({ batches: [batch], settlements: [settled] }),
      [paymentsRoute]: { body: { payments: [{ paymentId: '51', sent: 9700, state: 'CONFIRMED' }, { paymentId: '52', sent: 300, state: 'WAITING' }], nextAfter: '52' } },
    })
    const user = renderApp(`${page}?batch=${id}`)
    await user.click(await screen.findByRole('link', { name: 'See the payments of this batch' }))
    const payments = await region('Payments of this batch')
    expect((await payments.findByText('51')).closest('tr')).toHaveTextContent('₩9,700Confirmed')
    await user.click(payments.getByRole('button', { name: 'Next' }))
    expect(askedOf(received, paymentsRoute)).toEqual(['size=50', 'size=50&after=52'])
  })

  test('says what an empty list means, and nothing of a switch', async () => {
    serve(routesOf({}))
    renderApp(page)
    expect(await screen.findByText('No batch has been made yet.')).toBeInTheDocument()
    expect(screen.queryByText(/switched off/)).not.toBeInTheDocument()
    expect(screen.getByText(/While all payouts are stopped no merchant is listed/)).toBeInTheDocument()
  })

  test.each<[string, PayoutBatch, RegExp]>([
    ['work stopped', stopped, /has it checked again below\. The hold ends once every payment is as recorded/],
    ['draft stopped', stoppedDraft, /has it checked again below/],
  ])('lets an operator have a batch whose %s checked again, with a reason', async (_, shown, todo) => {
    const received = serve({
      ...routesOf({ role: 'OPERATOR', batches: [shown] }),
      [recheckRoute]: { body: { recheck, batch: shown } },
    })
    const user = renderApp(`${page}?batch=${id}`)
    expect(await screen.findByRole('note')).toHaveTextContent(todo)
    await user.click(await screen.findByRole('button', { name: 'Check again' }))
    expect(screen.getByRole('button', { name: 'Start the check' })).toBeDisabled()
    await user.click(screen.getByRole('button', { name: 'Cancel' }))
    await asksForTheCheck(user)

    expect(await screen.findByRole('status')).toHaveTextContent('The server kept the request as check 7')
    const sent = received.filter(({ url }) => url.endsWith('/recheck'))
    expect(sent).toHaveLength(1)
    expect(JSON.parse(sent[0]?.body ?? '')).toEqual({ reasonCode: 'SYSTEM_FAULT', reason: 'The entry was put right', requestKey: expect.any(String) as string })
    expect(screen.queryByRole('button', { name: 'Start the check' })).not.toBeInTheDocument()
  })

  test('sends the same request again when no answer came', async () => {
    const routes = { ...routesOf({ role: 'OPERATOR', batches: [stopped] }), [recheckRoute]: { status: 503 } as Reply }
    const received = serve(routes)
    const user = renderApp(`${page}?batch=${id}`)
    await asksForTheCheck(user)
    expect(await screen.findByText(/it is not known whether the server kept this/)).toBeInTheDocument()
    expect(screen.getByRole('textbox', { name: /^Reason for/ })).toBeDisabled()

    routes[recheckRoute] = { body: { recheck, batch: stopped } }
    await user.click(screen.getByRole('button', { name: 'Send the same request again' }))
    expect(await screen.findByRole('status')).toHaveTextContent('as check 7')
    const [first, second] = received.filter(({ url }) => url.endsWith('/recheck')).map(({ body }) => body)
    expect(second).toEqual(first)
  })

  test.each([
    ['PAYOUT_BATCH_NOT_STOPPED', /Nothing of this batch is stopped any more/],
    ['REQUEST_KEY_REUSED', /it goes with a new key/],
  ])('says what a refusal with %s means and that nothing changed', async (error, said) => {
    serve({
      ...routesOf({ role: 'OPERATOR', batches: [stopped] }),
      [recheckRoute]: { status: 409, body: { error, message: 'Said by the server.' } },
    })
    const user = renderApp(`${page}?batch=${id}`)
    await asksForTheCheck(user)
    expect(await screen.findByText(said)).toHaveTextContent('nothing changed')
    expect(screen.getByRole('button', { name: 'Start the check' })).toBeEnabled()
  })

  test('offers a viewer no check and says who has it done', async () => {
    serve(routesOf({ batches: [stopped] }))
    renderApp(`${page}?batch=${id}`)
    expect(await screen.findByText('An operator can have it checked again.')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Check again' })).not.toBeInTheDocument()
  })

  test('offers no check of a hold of the bank, and says beside a stop that the hold stays', async () => {
    const ofTheBank = { ...stopped, held: { number: 1, since: batch.since, reason: 'ANOTHER_OUTCOME', toldKind: 'REFUSAL', toldNumber: '90118' } }
    const routes = routesOf({ role: 'OPERATOR', batches: [{ ...ofTheBank, work: batch.work }] })
    serve(routes)
    const first = renderApp(`${page}?batch=${id}`)
    expect(await screen.findByRole('note')).toHaveTextContent('asks below to release the hold')
    expect(screen.queryByRole('button', { name: 'Check again' })).not.toBeInTheDocument()

    routes[`${listRoute}/${id}`] = { body: { batch: ofTheBank, statement: null, release: null } }
    await first.click(screen.getByRole('link', { name: 'See the payments of this batch' }))
    await first.click(screen.getByRole('button', { name: 'Stuck only' }))
    await first.click(await screen.findByRole('link', { name: '2071' }))
    expect(await screen.findByRole('button', { name: 'Check again' })).toBeInTheDocument()
    expect(screen.getByRole('note')).toHaveTextContent('asks below to release the hold')
    expect(screen.getByRole('note')).toHaveTextContent('The check leaves this hold as it is')
  })

  const heldByTheBank: PayoutBatch = {
    ...batch,
    stage: 'HELD',
    stuck: true,
    held: { number: 2, since: '2027-01-05T00:04:00Z', reason: 'ANOTHER_OUTCOME', toldKind: 'REFUSAL', toldNumber: '90118' },
  }
  const releasable: HoldRelease = { holds: 2, throughHold: 3, unmet: [], closesAs: null, statementsThrough: null, asked: null }
  const releaseRoute = `POST /api/money/ledger/payout-progress/batches/${id}/hold-release`
  const releaseKept = { release: { releaseId: 4, approvalId: 31, throughHold: 3, requestKey: 'k', askedAt: '2027-01-05T02:00:00Z' }, batch: heldByTheBank }

  async function asksForTheRelease(user: ReturnType<typeof renderApp>) {
    await user.click(await screen.findByRole('button', { name: 'Release the holds' }))
    await user.type(screen.getByRole('textbox', { name: /^Reason for/ }), 'Reconciled with the bank')
    await user.click(screen.getByRole('button', { name: 'Ask for the release' }))
  }

  test('lets an operator ask to release the holds it has seen, and says that another person approves and that nothing is sent', async () => {
    const received = serve({ ...routesOf({ role: 'OPERATOR', batches: [heldByTheBank], release: releasable }), [releaseRoute]: { status: 202, body: releaseKept } })
    const user = renderApp(`${page}?batch=${id}`)
    const box = await region('Release of the holds')
    expect(box.getByText('2 holds are open, the last of them hold 3.')).toBeInTheDocument()
    await user.click(await screen.findByRole('button', { name: 'Release the holds' }))
    expect(screen.getByText(/up to hold 3\. The ledger checks the bank records again when another staff member approves.*A release sends no money/)).toBeInTheDocument()
    expect(screen.getByRole('button', { name: 'Ask for the release' })).toBeDisabled()
    await user.click(screen.getByRole('button', { name: 'Cancel' }))
    await asksForTheRelease(user)

    expect(await screen.findByRole('status')).toHaveTextContent('as approval 31, for the holds up to hold 3. Another staff member approves it on the Approvals page. Until then the batch stays held.')
    const sent = received.filter(({ url }) => url.endsWith('/hold-release'))
    expect(sent).toHaveLength(1)
    expect(JSON.parse(sent[0]?.body ?? '')).toEqual({ reasonCode: 'CONFIRMED_WITH_THE_OTHER_SIDE', reason: 'Reconciled with the bank', requestKey: expect.any(String) as string })
  })

  test('shows what a release still needs in place of the button', async () => {
    const unmet = ['MOVEMENT_NOT_ON_THE_STATEMENT', 'STATEMENT_NOT_COMPLETE', 'RETURN_NOT_PROVEN', 'BANK_HOLIDAYS_NOT_LISTED', 'A_NEW_ONE']
    const release = { ...releasable, unmet, statementsThrough: '2027-01-20' }
    serve(routesOf({ role: 'OPERATOR', batches: [heldByTheBank], release }))
    renderApp(`${page}?batch=${id}`)
    const needs = await screen.findByRole('group', { name: 'What a release still needs' })
    expect(within(needs).getAllByRole('listitem').map((item) => item.textContent)).toEqual([
      'The transfer does not agree with one line of a bank statement, or the bank changed or withdrew that line.',
      'Not every bank statement from the day of the grant through 2027-01-20 has been compared. That day is the second banking day after the later of the grant and the last hold, and a line of this transfer could come until then.',
      'The bank sent money of this transfer back, and the ledger has not booked it as one return of the whole amount, or more came back than that return. The holds stay until the bank service proves the return. A return of a part or a second return cannot be finished here yet.',
      'The bank holidays after the last hold are not listed in this release, so the last statement to wait for is not known. A release that lists them is needed.',
      'A_NEW_ONE',
    ])
    expect(screen.queryByRole('button', { name: 'Release the holds' })).not.toBeInTheDocument()
  })

  test('names no day of the last statement while the ledger knows none', async () => {
    serve(routesOf({ role: 'OPERATOR', batches: [heldByTheBank], release: { ...releasable, unmet: ['STATEMENT_NOT_COMPLETE'] } }))
    renderApp(`${page}?batch=${id}`)
    const needs = await screen.findByRole('group', { name: 'What a release still needs' })
    expect(within(needs).getByRole('listitem')).toHaveTextContent(
      'Not every bank statement from the day of the grant to the second banking day after the last hold has been compared, so a line of this transfer could still come.',
    )
  })

  test.each<[string, number, RegExp]>([
    ['waits for another person', 3, /up to hold 3 was asked for .* and waits as approval 31\. Another staff member approves it on the Approvals page/],
    ['was overtaken by a later hold', 2, /up to hold 2 was asked for .* A hold came after it, so its approval releases nothing and a new request is needed/],
  ])('offers no second request while one %s', async (_, seen, said) => {
    const asked = { approvalId: 31, throughHold: seen, status: 'WAITING', askedAt: '2027-01-05T02:00:00Z' }
    serve(routesOf({ role: 'OPERATOR', batches: [heldByTheBank], release: { ...releasable, asked } }))
    renderApp(`${page}?batch=${id}`)
    const box = await region('Release of the holds')
    const link = box.getByRole('link', { name: 'Approvals page' })
    expect(link).toHaveAttribute('href', '/approvals')
    expect(link.parentElement).toHaveTextContent(said)
    expect(screen.queryByRole('button', { name: 'Release the holds' })).not.toBeInTheDocument()
  })

  test('offers a viewer no release and says who asks and who approves', async () => {
    serve(routesOf({ batches: [heldByTheBank], release: releasable }))
    renderApp(`${page}?batch=${id}`)
    expect(await screen.findByText('An operator can ask to release the holds, and another staff member approves it.')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Release the holds' })).not.toBeInTheDocument()
  })

  test('sends the same request for a release again when no answer came', async () => {
    const routes = { ...routesOf({ role: 'OPERATOR', batches: [heldByTheBank], release: releasable }), [releaseRoute]: { status: 503 } as Reply }
    const received = serve(routes)
    const user = renderApp(`${page}?batch=${id}`)
    await asksForTheRelease(user)
    expect(await screen.findByText(/it is not known whether the server kept this/)).toBeInTheDocument()

    routes[releaseRoute] = { status: 202, body: releaseKept }
    await user.click(screen.getByRole('button', { name: 'Send the same request again' }))
    expect(await screen.findByRole('status')).toHaveTextContent('as approval 31')
    const [first, second] = received.filter(({ url }) => url.endsWith('/hold-release')).map(({ body }) => body)
    expect(second).toEqual(first)
  })

  test.each([
    ['PAYOUT_HOLD_NOT_RELEASABLE', /can no longer prove what a release needs/],
    ['APPROVAL_ALREADY_OPEN', /already waits for its approval/],
    ['PAYOUT_BATCH_NOT_HELD', /is not held any more/],
  ])('says what a refusal of a release with %s means and that nothing changed', async (error, said) => {
    serve({
      ...routesOf({ role: 'OPERATOR', batches: [heldByTheBank], release: releasable }),
      [releaseRoute]: { status: 409, body: { error, message: 'Said by the server.' } },
    })
    const user = renderApp(`${page}?batch=${id}`)
    await asksForTheRelease(user)
    expect(await screen.findByText(said)).toHaveTextContent('nothing changed')
  })

  const openAndHeld: PayoutBatch = { ...heldByTheBank, stage: 'SENT', closedAt: null, closedAs: null, transactionNumber: null }
  const cancelRoute = `/api/banking/banking/payout-batches/${id}/cancel-requests`
  const cancelAsked = {
    cancelId: '7',
    batchId: id,
    answer: 'CANCELLED',
    cancelledNumber: '90131',
    askedBy: 'kim',
    reasonCode: 'CONFIRMED_WITH_THE_OTHER_SIDE',
    reason: 'The bank never proved it',
    reference: null,
    askedAt: '2027-01-06T01:00:00Z',
  }

  test('asks to close an open batch as cancelled once the ledger says a release closes it, and says that its payments leave in the next batch', async () => {
    const closes = { ...releasable, closesAs: 'CANCELLED' }
    const received = serve({ ...routesOf({ role: 'OPERATOR', batches: [openAndHeld], release: closes }), [releaseRoute]: { status: 202, body: releaseKept } })
    const user = renderApp(`${page}?batch=${id}`)
    await user.click(await screen.findByRole('button', { name: 'Close the batch as cancelled' }))
    expect(screen.queryByRole('button', { name: 'Release the holds' })).not.toBeInTheDocument()
    expect(
      screen.getByText(/You ask to close this batch as cancelled.*The bank confirmed that it does not pay the transfer.*no statement shows it.*can never be sent again.*go into the batch of the next payout day/),
    ).toBeInTheDocument()
    await user.type(screen.getByRole('textbox', { name: /^Reason for/ }), 'Reconciled with the bank')
    await user.click(screen.getByRole('button', { name: 'Ask to close the batch' }))

    expect(await screen.findByRole('status')).toHaveTextContent('as approval 31, to close the batch as cancelled. Another staff member approves it on the Approvals page. Until then the batch stays open and held.')
    expect(received.filter(({ url }) => url.endsWith('/hold-release'))).toHaveLength(1)
  })

  test('lets an operator ask the bank to cancel the transfer of an open batch, and shows who asked and what the bank answered', async () => {
    const routes = {
      ...routesOf({ role: 'OPERATOR', batches: [openAndHeld], release: { ...releasable, unmet: ['OUTCOME_NOT_PROVEN'] } }),
      [`GET ${cancelRoute}`]: { body: { cancelRequests: [], cancelledNumber: null } } as Reply,
      [`POST ${cancelRoute}`]: { status: 201, body: cancelAsked } as Reply,
    }
    const received = serve(routes)
    const user = renderApp(`${page}?batch=${id}`)
    const box = await region('Cancel at the bank')
    expect(box.getByText(/Nobody has asked the bank to cancel this transfer/)).toBeInTheDocument()
    await user.click(box.getByRole('button', { name: 'Ask the bank to cancel' }))
    expect(box.getByText(/A cancel sends no money and closes nothing.*two people close it as cancelled/)).toBeInTheDocument()
    await user.type(box.getByRole('textbox', { name: /^Reason for/ }), 'The bank never proved it')
    routes[`GET ${cancelRoute}`] = { body: { cancelRequests: [cancelAsked], cancelledNumber: '90131' } }
    await user.click(box.getByRole('button', { name: 'Ask the bank' }))

    expect(await box.findByRole('status')).toHaveTextContent('The bank confirmed under bank number 90131 that it does not pay this transfer.')
    const sent = received.filter(({ method, url }) => method === 'POST' && url.endsWith('/cancel-requests'))
    expect(sent).toHaveLength(1)
    expect(JSON.parse(sent[0]?.body ?? '')).toEqual({ reasonCode: 'CONFIRMED_WITH_THE_OTHER_SIDE', reason: 'The bank never proved it' })
    const asked = within(await box.findByRole('list', { name: 'Cancels asked of the bank, the newest first' })).getAllByRole('listitem')
    expect(asked[0]).toHaveTextContent('by kim')
    expect(asked[0]).toHaveTextContent('The bank answered that the transfer is cancelled, bank number 90131')
    expect(asked[0]).toHaveTextContent('The bank never proved it')
    expect(box.getByText(/The bank confirms under bank number 90131 that it does not pay this transfer/)).toBeInTheDocument()
  })

  test.each([
    ['NO_ANSWER', 'The bank did not answer, so nothing is confirmed. Ask again later.'],
    ['STILL_PROCESSING', 'The bank answered that it still processes the transfer, so nothing is confirmed. Ask again later.'],
    ['LANDED', 'The bank answered that the money arrived, so there is nothing to cancel. The batch ends by what the bank proves.'],
    ['NEVER_RECEIVED', 'The bank answered that it never received the transfer. That is not a cancel of this transfer, so nothing is confirmed.'],
  ])('says what an answer of %s to a cancel means and confirms nothing', async (answer, said) => {
    const unconfirmed = { ...cancelAsked, answer, cancelledNumber: null }
    serve({
      ...routesOf({ role: 'OPERATOR', batches: [openAndHeld] }),
      [`GET ${cancelRoute}`]: { body: { cancelRequests: [unconfirmed], cancelledNumber: null } },
      [`POST ${cancelRoute}`]: { status: 201, body: unconfirmed },
    })
    const user = renderApp(`${page}?batch=${id}`)
    const box = await region('Cancel at the bank')
    expect(box.getByText(/The bank has not confirmed that it does not pay this transfer/)).toBeInTheDocument()
    await user.click(box.getByRole('button', { name: 'Ask the bank to cancel' }))
    await user.type(box.getByRole('textbox', { name: /^Reason for/ }), 'Again')
    await user.click(box.getByRole('button', { name: 'Ask the bank' }))
    expect(await box.findByRole('status')).toHaveTextContent(said)
  })

  test.each([
    ['PAYOUT_BATCH_NOT_SENT', /Nothing shows that the transfer was sent to the bank/],
    ['PAYOUT_BATCH_OUTCOME_PROVEN', /The bank proved how the transfer ended/],
    ['PAYOUT_REQUEST_OF_ANOTHER_TRANSFER', /Another transfer carries the request id of this batch/],
  ])('says what a refusal of a cancel with %s means and that nothing was asked of the bank', async (error, said) => {
    serve({
      ...routesOf({ role: 'OPERATOR', batches: [openAndHeld] }),
      [`GET ${cancelRoute}`]: { body: { cancelRequests: [], cancelledNumber: null } },
      [`POST ${cancelRoute}`]: { status: 409, body: { error, message: 'Said by the server.' } },
    })
    const user = renderApp(`${page}?batch=${id}`)
    const box = await region('Cancel at the bank')
    await user.click(box.getByRole('button', { name: 'Ask the bank to cancel' }))
    await user.type(box.getByRole('textbox', { name: /^Reason for/ }), 'Again')
    await user.click(box.getByRole('button', { name: 'Ask the bank' }))
    expect(await box.findByText(said)).toHaveTextContent('nothing was asked of the bank')
  })

  test('asks the bank again when no answer said whether a cancel was kept, because the bank cancels a transfer once', async () => {
    const routes: Record<string, Reply> = {
      ...routesOf({ role: 'OPERATOR', batches: [openAndHeld] }),
      [`GET ${cancelRoute}`]: { body: { cancelRequests: [], cancelledNumber: null } },
      [`POST ${cancelRoute}`]: { status: 503 },
    }
    const received = serve(routes)
    const user = renderApp(`${page}?batch=${id}`)
    const box = await region('Cancel at the bank')
    await user.click(box.getByRole('button', { name: 'Ask the bank to cancel' }))
    await user.type(box.getByRole('textbox', { name: /^Reason for/ }), 'Again')
    await user.click(box.getByRole('button', { name: 'Ask the bank' }))
    expect(await box.findByText(/it is not known whether the bank was asked/)).toBeInTheDocument()

    routes[`POST ${cancelRoute}`] = { status: 201, body: cancelAsked }
    await user.click(box.getByRole('button', { name: 'Ask the bank again' }))
    expect(await box.findByRole('status')).toHaveTextContent('bank number 90131')
    const [first, second] = received.filter(({ method, url }) => method === 'POST' && url.endsWith('/cancel-requests')).map(({ body }) => body)
    expect(second).toEqual(first)
  })

  test('offers a viewer no cancel and says who asks for it', async () => {
    serve({ ...routesOf({ batches: [openAndHeld] }), [`GET ${cancelRoute}`]: { body: { cancelRequests: [], cancelledNumber: null } } })
    renderApp(`${page}?batch=${id}`)
    const box = await region('Cancel at the bank')
    expect(box.getByText('An operator can ask the bank to cancel the transfer.')).toBeInTheDocument()
    expect(box.queryByRole('button', { name: 'Ask the bank to cancel' })).not.toBeInTheDocument()
  })

  test('keeps the cancels that were asked of a batch that ended and offers no further one', async () => {
    serve({ ...routesOf({ role: 'OPERATOR', batches: [heldByTheBank] }), [`GET ${cancelRoute}`]: { body: { cancelRequests: [cancelAsked], cancelledNumber: null } } })
    renderApp(`${page}?batch=${id}`)
    const ended = await region('Cancel at the bank')
    expect(ended.getByText(/by kim/)).toBeInTheDocument()
    expect(ended.queryByRole('button', { name: 'Ask the bank to cancel' })).not.toBeInTheDocument()
  })

  test('shows nothing of a cancel where the bank service keeps no transfer of the batch', async () => {
    serve(routesOf({ role: 'OPERATOR', batches: [openAndHeld], release: releasable }))
    renderApp(`${page}?batch=${id}`)
    await region('Release of the holds')
    expect(screen.queryByRole('region', { name: 'Cancel at the bank' })).not.toBeInTheDocument()
    expect(screen.queryByRole('alert')).not.toBeInTheDocument()
  })

  test('keeps every hold of a batch with what was said, how it ended and who released it', async () => {
    const holds: HoldKept[] = [
      { number: 2, since: '2027-01-06T00:00:00Z', reason: 'TOLD_BY_BANKING', toldKind: 'HOLD', toldNumber: null, toldHold: 2, endedAt: null, endedBecause: null, release: null },
      {
        number: 1,
        since: '2027-01-05T00:04:00Z',
        reason: 'ANOTHER_OUTCOME',
        toldKind: 'REFUSAL',
        toldNumber: '90118',
        toldHold: null,
        endedAt: '2027-01-05T03:00:00Z',
        endedBecause: 'RELEASED',
        release: { approvalId: 31, throughHold: 1, requestedBy: 'kim', approvedBy: 'lee' },
      },
    ]
    serve(routesOf({ role: 'OPERATOR', batches: [heldByTheBank], holds }))
    renderApp(`${page}?batch=${id}`)
    const kept = within(await screen.findByRole('list', { name: 'Holds of this batch, the newest first' })).getAllByRole('listitem')
    expect(kept[0]).toHaveTextContent('Hold 2')
    expect(kept[0]).toHaveTextContent('Open')
    expect(kept[0]).toHaveTextContent('hold 2 of banking-service')
    expect(kept[1]).toHaveTextContent('Hold 1')
    expect(kept[1]).toHaveTextContent('by approval 31, which had seen the holds up to hold 1, asked for by kim and approved by lee')
  })

  test('says while a check runs that it counts from the first payment and that the hold ends by itself', async () => {
    const checking = { ...stopped, work: [work('CONFIRMATION', { state: 'WAITING', payments: 0, doneAt: null })] }
    serve(routesOf({ role: 'OPERATOR', batches: [checking], rechecks: [recheck] }))
    renderApp(`${page}?batch=${id}`)
    expect(await screen.findByRole('note')).toHaveTextContent('being checked again from the first one')
    expect(screen.getByRole('note')).toHaveTextContent('The hold ends by itself')
    expect(await screen.findByText('Being checked')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Check again' })).not.toBeInTheDocument()
  })

  test('keeps who had a batch checked again, when, why, where it had stopped and how it ended', async () => {
    const passed = { ...recheck, recheckId: 8, outcome: 'PASSED', heldSince: '2027-01-05T00:04:00Z', holdEndedAt: '2027-01-05T02:00:00Z' }
    const received = serve(
      routesOf({ batches: [batch], rechecks: [passed, { ...recheck, outcome: 'STOPPED_AGAIN', staff: null }], nextRechecks: 7 }),
    )
    const user = renderApp(`${page}?batch=${id}`)
    const history = await region('Checks asked for by staff')
    const [first, second] = await history.findAllByRole('listitem')
    expect(first).toHaveTextContent('kim')
    expect(first).toHaveTextContent('The entry was put right, reference INC-12')
    expect(first).toHaveTextContent('Payment 701 is not as the ledger recorded it')
    expect(first).toHaveTextContent('All as recorded')
    expect(first).toHaveTextContent('Held from Jan 5, 2027')
    expect(second).toHaveTextContent('a staff member who is not named')
    expect(second).toHaveTextContent('Stopped again')
    await user.click(history.getByRole('button', { name: 'Older' }))
    expect(askedOf(received, `${listRoute}/${id}/rechecks`).at(-1)).toBe('before=7')
  })

  test('has plain words for every reason of the API contract', () => {
    const contract = readFileSync(resolve(import.meta.dirname, '../../../../../docs/api-contract.md'), 'utf8')
    const listed = /^\| `waits\[\]\.reason` \| `one of ([A-Z_, ]+)`/m.exec(contract)?.[1]?.split(', ') ?? []
    expect(listed.length).toBeGreaterThan(15)
    for (const reason of listed) expect(reasonOf(reason).label, reason).not.toBe(reason)
  })
})
