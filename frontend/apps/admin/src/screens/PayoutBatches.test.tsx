import { fakeServer, type ReceivedRequest, type Reply } from '@jaypay/api/testing'
import { screen, within } from '@testing-library/react'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { describe, expect, test } from 'vitest'
import type { BatchSettlement, BatchWork, OnTheStatement, PayoutBatch } from '../api/payoutBatches'
import { region, renderApp, signedInAs } from '../test/render'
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

const matched: OnTheStatement[] = [{ step: 'MOVEMENT', state: 'MATCHED', day: '2027-01-05' }]

type Shown = {
  batches?: PayoutBatch[]
  waits?: object[]
  settlements?: BatchSettlement[]
  statement?: OnTheStatement[] | null
  paysByBatch?: boolean
  nextBatches?: string
  nextWaits?: string
}

function routesOf({ batches = [], waits = [], settlements = [], statement = null, paysByBatch = true, nextBatches, nextWaits }: Shown) {
  const routes: Record<string, Reply> = {
    ...signedInAs('VIEWER'),
    [listRoute]: { body: { batches, nextAfter: nextBatches ?? null } },
    [waitsRoute]: { body: { paysByBatch, waits, nextAfter: nextWaits ?? null } },
    [settledRoute]: { body: { batches: settlements } },
  }
  for (const shown of batches) routes[`${listRoute}/${shown.batchId}`] = { body: { batch: shown, statement } }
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
  ])('shows the steps of a batch that %s', async (_, shownBatch, states) => {
    serve(routesOf({ batches: [shownBatch] }))
    renderApp(`${page}?batch=${id}`)
    expect(statesOf(await steps())).toBe(states)
    expect(screen.queryByRole('note')).not.toBeInTheDocument()
  })

  test('says first of a held batch why, since when, what is proven and who does what, and offers no action', async () => {
    const held = {
      ...batch,
      stage: 'HELD',
      stuck: true,
      since: '2027-01-05T00:04:00Z',
      held: { since: '2027-01-05T00:04:00Z', reason: 'ANOTHER_OUTCOME', toldKind: 'REFUSAL', toldNumber: '90118' },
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
    expect(note).toHaveTextContent('There is no action yet that lifts a hold')
    const card = await region('Merchant 2071')
    expect(card.queryByRole('button')).not.toBeInTheDocument()
    expect((await steps())[5]?.text).toContain('does not go on while the batch is held')
  })

  test('adds a step for the money that came back and says that nothing sends it again', async () => {
    const returned = {
      ...batch,
      stage: 'RETURNED',
      stuck: true,
      since: '2027-01-05T06:40:00Z',
      returnedAt: '2027-01-05T06:40:00Z',
      returnNumber: '90166',
      work: [work('CONFIRMATION'), work('REVERSAL')],
    }
    serve(routesOf({ batches: [returned], settlements: [settled], statement: [...matched, { step: 'RETURN', state: 'NOT_YET', day: null }] }))
    renderApp(`${page}?batch=${id}`)

    expect(await screen.findByRole('note')).toHaveTextContent('nothing sends it a second time by itself yet')
    const shown = await steps()
    expect(shown).toHaveLength(8)
    expect(shown[7]?.state).toBe('warn')
    expect(shown[7]?.text).toContain('bank number 90166')
    expect(shown[7]?.text).toContain('1,204 payments taken back')
    expect(shown[7]?.text).toContain('No line of a statement yet')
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

  test('shows a reason, a stage, a hold and a state this version does not know as they are', async () => {
    const later = {
      ...batch,
      stage: 'A_STAGE_OF_LATER',
      closedAs: 'AN_END_OF_LATER',
      held: { since: batch.since, reason: 'A_HOLD_OF_LATER', toldKind: 'A_KIND_OF_LATER', toldNumber: null },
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

  test('says that payouts by batch are switched off, and what an empty list means', async () => {
    serve(routesOf({ paysByBatch: false }))
    renderApp(page)
    expect(await screen.findByText(/Payouts by batch are switched off/)).toBeInTheDocument()
    expect(screen.getByText('No batch has been made yet.')).toBeInTheDocument()
    expect(screen.getByText(/While all payouts are stopped no merchant is listed/)).toBeInTheDocument()
  })

  test('has plain words for every reason of the API contract', () => {
    const contract = readFileSync(resolve(import.meta.dirname, '../../../../../docs/api-contract.md'), 'utf8')
    const listed = /^\| `waits\[\]\.reason` \| `one of ([A-Z_, ]+)`/m.exec(contract)?.[1]?.split(', ') ?? []
    expect(listed.length).toBeGreaterThan(15)
    for (const reason of listed) expect(reasonOf(reason).label, reason).not.toBe(reason)
  })
})
