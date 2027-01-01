import { fakeRoutes, fakeServer, heldReply, jsonBody, type ReceivedRequest, type Reply } from '@jaypay/api/testing'
import { screen, waitFor, within } from '@testing-library/react'
import { describe, expect, test } from 'vitest'
import { region, renderApp, signedInAs, type TestRole } from '../test/render'

const page = '/payment-ledger-check'
const base = '/api/payment/payment'
const listOf = (state: string) => `GET ${base}/ledger-findings?state=${state}`
const openRoute = listOf('open')
const acceptedRoute = listOf('accepted')
const notComparedRoute = listOf('not-compared')
const stillOpenRoute = listOf('still-open')
const passesRoute = `GET ${base}/ledger-passes`
const acceptRoute = `POST ${base}/ledger-findings/7/accept`
const withdrawRoute = `POST ${base}/ledger-findings/7/withdraw`
const actionsRoute = `GET ${base}/ledger-findings/7/actions`

const debitOf = (paymentId: number | string) => `payment-${String(paymentId)}-decrease`

const finding = {
  findingId: 7,
  paymentId: 41 as number | null,
  refundId: null as number | null,
  entryKey: null as string | null,
  postingXid: null as string | null,
  kind: 'DEBIT_DIFFERS',
  state: 'OPEN',
  passesSeen: 3,
  firstPassId: 10,
  lastPassId: 12,
  firstSeenAt: '2026-12-22T01:00:00.000Z',
  lastSeenAt: '2026-12-22T03:00:00.000Z',
  paymentService: 'PAID, payer 1, merchant 2, price 600, fee 18, currency KRW',
  ledger: 'DEBITED, payer 1, merchant 2, price 500, fee 18, currency KRW',
  clearedPassId: null,
  clearedAt: null,
  lastAction: null as object | null,
}

const failedButDebited = {
  ...finding,
  kind: 'DEBIT_OF_A_FAILED_PAYMENT',
  paymentService: 'FAILED, payer 1, merchant 2, price 600, fee 18, currency KRW',
}

const acceptance = {
  actionId: 4,
  action: 'ACCEPT',
  staff: 'operator-kim',
  reasonCode: 'SYSTEM_FAULT',
  reason: 'Given back',
  reference: 'ADJ-7',
  paymentService: finding.paymentService,
  ledger: finding.ledger,
  actedAt: '2026-12-22T04:00:00.000Z',
}

const accepted = { ...finding, state: 'ACCEPTED', lastAction: acceptance }

const pass = {
  passId: 12,
  phase: 'ENDED',
  result: 'MISMATCH' as string | null,
  startedAt: '2026-12-22T03:00:00.000Z',
  movedAt: '2026-12-22T03:02:00.000Z',
  endedAt: '2026-12-22T03:02:00.000Z' as string | null,
  startedBy: 'TIMER',
  askedByChange: null as number | null,
  stopAskedByChange: null as number | null,
  stopped: false,
  gaveUp: false,
  asksFailed: 0,
  leasedBy: null,
  leasedUntil: null,
  walkFrom: '900' as string | null,
  walkUntil: '950' as string | null,
  walkAfter: null as string | null,
  walkBoundSince: '2026-12-22T03:00:00.000Z',
  walked: true,
  walkStoppedBy: null as string | null,
  ledgerWentBack: false,
  entriesRead: 70,
  paymentEntries: 33,
  refundEntries: 4,
  entriesNotAsked: 0,
  entriesWithoutATransactionId: false,
  compareFrom: 100,
  comparedTo: 240,
  compareUntil: 240,
  paymentsRead: 141,
  matched: 135,
  stillOpen: 5,
  differing: 1,
  notCompared: 0,
  refundCompareFrom: 20,
  refundComparedTo: 28,
  refundCompareUntil: 28,
  refundsRead: 11,
  refundsMatched: 6,
  refundsOpen: 3,
  refundsDiffering: 2,
  refundsNotCompared: 0,
  findings: 1 as number | null,
}

const running = { ...pass, passId: 13, phase: 'COMPARING', result: null, endedAt: null, findings: null, comparedTo: 180 }
const whole = { ...pass, result: 'PASS', findings: 0, differing: 0 }
const incomplete = { ...pass, result: 'INCOMPLETE' }

const findings = (...listed: object[]) => ({ body: { findings: listed, nextBefore: null as number | null } })
const passes = (...listed: object[]) => ({ body: { passes: listed, nextBefore: null as number | null } })
const refusal = (status: number, error: string, message = 'Said by the server.') => ({ status, body: { error, message } })

function routesOf(role: TestRole = 'OPERATOR') {
  return {
    ...signedInAs(role),
    [passesRoute]: passes(pass),
    [openRoute]: findings(finding),
    [acceptedRoute]: findings(),
    [notComparedRoute]: findings(),
    [stillOpenRoute]: findings(),
  }
}

type Routes = Partial<Record<string, Reply | Promise<Reply>>>

function changingRoutes(first: Routes) {
  const routes = { ...first }
  const received = fakeServer((request) => routes[`${request.method} ${request.url}`] ?? { status: 404 })
  return { received, change: (next: Routes) => Object.assign(routes, next) }
}

function sentTo(received: ReceivedRequest[], route: string) {
  return received.filter((request) => `${request.method} ${request.url}` === route)
}

const open = () => region('Differences a person looks at')
const acceptedOnes = () => region('Accepted differences')
const rowOf = async (name: RegExp) => within(await (await open()).findByRole('row', { name }))
const passRow = async (name: RegExp) => within(await (await region('Recent passes')).findByRole('row', { name }))

async function accepts(user: ReturnType<typeof renderApp>) {
  await user.type(await screen.findByLabelText('Reason for finding 7'), ' Given back ')
  await user.type(screen.getByLabelText('Evidence for finding 7'), 'ADJ-7')
  await user.click(screen.getByRole('button', { name: 'Accept' }))
}

describe('the check of the payments against the ledger', () => {
  test('shows what differs, and keeps what was not compared and what had not ended apart, without an action', async () => {
    fakeRoutes({
      ...routesOf(),
      [openRoute]: findings(),
      [notComparedRoute]: findings({ ...finding, findingId: 6, paymentId: 46, kind: 'NOT_COMPARED', state: 'NOT_COMPARED' }),
      [stillOpenRoute]: findings({ ...finding, findingId: 5, paymentId: 45, kind: 'STILL_OPEN', state: 'STILL_OPEN', ledger: 'NOTHING' }),
    })
    renderApp(page)

    const notCompared = within(await (await region('Not compared')).findByRole('row', { name: /Payment 46/ }))
    expect(notCompared.getByText('Not compared')).toBeInTheDocument()
    const stillOpen = within(await (await region('Not ended')).findByRole('row', { name: /Payment 45/ }))
    expect(stillOpen.getByText('The payment has not ended')).toBeInTheDocument()
    expect(stillOpen.getByText('NOTHING')).toBeInTheDocument()
    expect((await open()).queryByRole('row')).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Accept' })).not.toBeInTheDocument()
    expect(screen.queryByLabelText(/^Reason for/)).not.toBeInTheDocument()
    expect(screen.getByRole('link', { name: 'Payment ledger check' })).toHaveAttribute('aria-current', 'page')
  })

  test('a viewer reads both sides, the history and what is urgent, and has no action', async () => {
    fakeRoutes({ ...routesOf('VIEWER'), [openRoute]: findings(failedButDebited), [acceptedRoute]: findings({ ...accepted, findingId: 5, paymentId: 45 }) })
    renderApp(page)

    const row = await rowOf(/Payment 41/)
    expect(row.getByText(failedButDebited.paymentService)).toBeInTheDocument()
    expect(row.getByText(failedButDebited.ledger)).toBeInTheDocument()
    expect(row.getByText(/^Urgent: the payment failed/)).toBeInTheDocument()
    const taken = within(await (await acceptedOnes()).findByRole('row', { name: /Payment 45/ }))
    expect(taken.getByText(/operator-kim/)).toHaveTextContent('System fault: Given back, evidence ADJ-7')
    expect(screen.getAllByRole('button', { name: 'Show history' })).toHaveLength(2)
    expect(screen.queryByRole('button', { name: 'Accept' })).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Withdraw' })).not.toBeInTheDocument()
    expect(screen.queryByLabelText(/^Reason for/)).not.toBeInTheDocument()
  })

  test('names an entry no payment can have by its key and its transaction, digit by digit', async () => {
    const entryKey = debitOf('0041')
    const entry = {
      ...finding,
      paymentId: null,
      entryKey,
      postingXid: '18446744073709551615',
      kind: 'DEBIT_WITHOUT_A_PAYMENT',
    }
    fakeRoutes({ ...routesOf(), [openRoute]: findings(entry), [acceptRoute]: { body: { ...entry, state: 'ACCEPTED', lastAction: acceptance } } })
    const user = renderApp(page)

    const row = await rowOf(new RegExp(entryKey))
    expect(row.getByText(`Entry ${entryKey}`)).toBeInTheDocument()
    expect(row.getByText('Posted by transaction 18446744073709551615')).toBeInTheDocument()
    expect(row.queryByText(/^Payment/)).not.toBeInTheDocument()
    await accepts(user)
    expect(await screen.findByRole('status')).toHaveTextContent(`Finding 7 of the entry ${entryKey} is accepted as it was shown.`)
  })

  test('says that a payment id is not exact instead of showing another one, and still lists the others', async () => {
    fakeRoutes({
      ...routesOf(),
      [openRoute]: { text: JSON.stringify(findings({ ...finding, findingId: 8 }, finding).body).replace('"paymentId":41', '"paymentId":9223372036854775807') },
    })
    renderApp(page)

    expect(await (await open()).findByText(/^A payment whose id is too large to be shown exactly/)).toBeInTheDocument()
    expect(await rowOf(/Payment 41/)).toBeDefined()
    expect(screen.queryByText(/92233720368547/)).not.toBeInTheDocument()
  })

  test('puts a failed payment that was debited above the others and says what comes before an acceptance', async () => {
    fakeRoutes({
      ...routesOf(),
      [openRoute]: { body: { findings: [{ ...finding, findingId: 9, paymentId: 49 }, failedButDebited], nextBefore: 7 } },
    })
    renderApp(page)

    const urgent = await rowOf(/Payment 41/)
    const [, first] = (await open()).getAllByRole('row')
    expect(first).toHaveTextContent('Payment 41')
    const advice = urgent.getByText(/An acceptance gives the payer no money back/)
    expect(advice).toHaveTextContent('First see whether an adjustment that names this payment gave the price back already')
    expect(advice).toHaveTextContent('wait until it is approved and recorded')
    expect(advice).toHaveTextContent('Then give the id of its request as the evidence')
    expect(urgent.getByRole('link', { name: 'Ledger page' })).toHaveAttribute('href', '/ledger')
    expect((await rowOf(/Payment 49/)).queryByText(/gives the payer no money back/)).not.toBeInTheDocument()
    expect((await open()).getByText(/Older pages hold more differences, and an urgent one can be among them/)).toBeInTheDocument()
  })

  test.each([
    ['ENTRY_OF_A_REFUND_NOT_MADE', /^Urgent: the ledger gave the money back, and payment-service says that the refund did not happen\. Do not refund the payment again and do not close the refund$/],
    ['REFUND_ENTRY_WITHOUT_A_REFUND', /^Urgent: the ledger gave money back for a refund that payment-service does not have\. Do not refund the payment again$/],
    ['REFUNDS_OVER_THE_PAYMENT', /^Urgent: the ledger gave back more than the payment\. Do not refund the payment again$/],
  ])('puts %s above the others and says that nobody refunds again', async (kind, warning) => {
    const refundId = kind === 'REFUNDS_OVER_THE_PAYMENT' ? null : 3
    fakeRoutes({ ...routesOf(), [openRoute]: findings({ ...finding, findingId: 9, paymentId: 49 }, { ...finding, kind, refundId }) })
    renderApp(page)

    const urgent = await rowOf(/ayment 41/)
    expect((await open()).getAllByRole('row')[1]).toHaveTextContent('ayment 41')
    expect(urgent.getByText(warning)).toBeInTheDocument()
    expect(urgent.queryByText(/gives the payer no money back/)).not.toBeInTheDocument()
    expect((await rowOf(/Payment 49/)).queryByText(/^Urgent/)).not.toBeInTheDocument()
  })

  test('names a refund by its number and its payment, with the entry it is about', async () => {
    const refund = { ...finding, refundId: 3, entryKey: 'refund:41:3', kind: 'REFUND_ENTRY_WITHOUT_A_REFUND' }
    fakeRoutes({
      ...routesOf(),
      [openRoute]: findings(refund),
      [acceptRoute]: { body: { ...refund, state: 'ACCEPTED', lastAction: acceptance } },
      [notComparedRoute]: findings({ ...finding, findingId: 6, refundId: 4, kind: 'REFUND_NOT_COMPARED', state: 'NOT_COMPARED' }),
      [stillOpenRoute]: findings({ ...finding, findingId: 5, refundId: 5, kind: 'REFUND_STILL_OPEN', state: 'STILL_OPEN' }),
    })
    const user = renderApp(page)

    const row = await rowOf(/Refund 3 of payment 41/)
    expect(row.getByText('Money given back without a refund')).toBeInTheDocument()
    expect(row.getByText('Entry refund:41:3')).toBeInTheDocument()
    const notCompared = within(await (await region('Not compared')).findByRole('row', { name: /Refund 4 of payment 41/ }))
    expect(notCompared.getByText('The refund was not compared')).toBeInTheDocument()
    const stillOpen = within(await (await region('Not ended')).findByRole('row', { name: /Refund 5 of payment 41/ }))
    expect(stillOpen.getByText('The refund has not ended')).toBeInTheDocument()
    await accepts(user)
    expect(await screen.findByRole('status')).toHaveTextContent('Finding 7 of refund 3 of payment 41 is accepted as it was shown.')
  })

  test('names what differs about the payout of a payment', async () => {
    const payout = (findingId: number, paymentId: number, kind: string) => ({ ...finding, findingId, paymentId, kind })
    fakeRoutes({
      ...routesOf(),
      [openRoute]: findings(
        payout(8, 51, 'PAYOUT_WITHOUT_AN_ENTRY'),
        payout(9, 52, 'ENTRY_OF_A_PAYOUT_NOT_MADE'),
        payout(10, 53, 'PAYOUT_DIFFERS'),
      ),
    })
    renderApp(page)

    expect((await rowOf(/Payment 51/)).getByText('A payout without its entry in the ledger')).toBeInTheDocument()
    expect((await rowOf(/Payment 52/)).getByText('An entry of a payout that payment-service did not make')).toBeInTheDocument()
    const differs = await rowOf(/Payment 53/)
    expect(differs.getByText('The ledger keeps another payout than the payment')).toBeInTheDocument()
    expect(differs.queryByText(/^Urgent/)).not.toBeInTheDocument()
  })

  test('does not show a refund id that a browser cannot keep exactly', async () => {
    fakeRoutes({
      ...routesOf(),
      [openRoute]: { text: JSON.stringify(findings({ ...finding, refundId: 3 }).body).replace('"refundId":3', '"refundId":9223372036854775807') },
    })
    renderApp(page)

    expect(await rowOf(/A refund whose id is too large to be shown exactly, of payment 41/)).toBeDefined()
    expect(screen.queryByText(/92233720368547/)).not.toBeInTheDocument()
  })

  test('says what a pass read and counted of the refunds', async () => {
    fakeRoutes({
      ...routesOf(),
      [passesRoute]: passes({ ...running, phase: 'COMPARING_REFUNDS', refundComparedTo: 25 }, pass, {
        ...whole,
        passId: 11,
        refundCompareFrom: 20,
        refundComparedTo: 20,
        refundCompareUntil: 20,
      }),
    })
    renderApp(page)

    const runs = await passRow(/^13 /)
    expect(runs.getByText('Running: compares the new refunds')).toBeInTheDocument()
    expect(runs.getByText('Refunds: after 20 up to 25, of those up to 28')).toBeInTheDocument()
    const ended = await passRow(/^12 /)
    expect(ended.getByText('Refunds: after 20 up to 28')).toBeInTheDocument()
    for (const counted of ['Read: 11', 'Matched: 6', 'Not ended: 3', 'Differing: 2', 'Not compared: 0', 'Entries: 4']) {
      expect(ended.getByText(counted)).toBeInTheDocument()
    }
    expect((await passRow(/^11 /)).getByText('Refunds: no new one')).toBeInTheDocument()
  })

  test('says which pass a staff member asked for', async () => {
    fakeRoutes({ ...routesOf(), [passesRoute]: passes({ ...whole, passId: 13, startedBy: 'STAFF', askedByChange: 7 }, whole) })
    renderApp(page)

    const byStaff = 'Asked for by a staff member, change 7'
    expect((await passRow(/^13 /)).getByText(byStaff)).toBeInTheDocument()
    expect((await passRow(/^12 /)).queryByText(byStaff)).not.toBeInTheDocument()
    expect((await region('Recent passes')).getByRole('link', { name: 'Scheduled jobs' })).toHaveAttribute('href', '/scheduled-jobs')
  })

  test('does not ask for an adjustment again where the acceptance is withdrawn', async () => {
    fakeRoutes({ ...routesOf(), [openRoute]: findings(), [acceptedRoute]: findings({ ...accepted, kind: 'DEBIT_OF_A_FAILED_PAYMENT' }) })
    renderApp(page)

    expect(await screen.findByRole('button', { name: 'Withdraw' })).toBeInTheDocument()
    expect(screen.queryByText(/gives the payer no money back/)).not.toBeInTheDocument()
    expect(screen.queryByText(/Older pages hold more/)).not.toBeInTheDocument()
  })

  test('says what each pass read', async () => {
    fakeRoutes({
      ...routesOf(),
      [passesRoute]: passes(
        { ...running, walked: false, walkFrom: '950', walkUntil: '990', walkAfter: '970', phase: 'WALKING', comparedTo: 240, compareFrom: 240, compareUntil: 300 },
        pass,
        { ...whole, passId: 11, compareFrom: 0, comparedTo: 100, compareUntil: 100, walkFrom: null, walkUntil: '900' },
        { ...whole, passId: 10, compareFrom: 100, comparedTo: 100, compareUntil: 100, walkFrom: null, walkUntil: null, walked: false, result: 'INCOMPLETE' },
      ),
    })
    renderApp(page)

    const runs = await passRow(/^13 /)
    expect(runs.getByText('Running: walks the journal')).toBeInTheDocument()
    expect(runs.getByText('Not yet')).toBeInTheDocument()
    expect(runs.getByText(/^Last moved /)).toBeInTheDocument()
    expect(runs.getByText('Payments: none of those after 240 up to 300')).toBeInTheDocument()
    expect(runs.getByText('Entries of the journal: from transaction 950 up to transaction 990, only up to the place 970')).toBeInTheDocument()
    expect(runs.queryByText('The walk of the journal did not reach its end')).not.toBeInTheDocument()
    const ended = await passRow(/^12 /)
    expect(ended.getByText('Payments: after 100 up to 240')).toBeInTheDocument()
    expect(ended.getByText('Entries of the journal: from transaction 900 up to transaction 950')).toBeInTheDocument()
    const first = await passRow(/^11 /)
    expect(first.getByText('No difference in what it read')).toBeInTheDocument()
    expect(first.getByText('Payments: from the first up to 100')).toBeInTheDocument()
    expect(first.getByText('Entries of the journal: from the first up to transaction 900')).toBeInTheDocument()
    const nothing = await passRow(/^10 /)
    expect(nothing.getByText('Payments: no new one')).toBeInTheDocument()
    expect(nothing.getByText('Entries of the journal: none')).toBeInTheDocument()
  })

  const wentBack = /The ledger went back/
  const stopped = /The walk of the journal stopped/
  const heldBack = /held the walk of the journal back/
  const notAsked = /could not be asked for again/
  const noTransactionId = /entries of before 0\.21\.0 that no walk sees/
  const gaveUp = /so the pass gave up/
  const stoppedByAPause = /A pause of the check stopped the pass before its end\. Scheduled jobs says who paused it and why/
  const didNotReach = /did not reach its end/
  const notComparedFact = /^Payments that could not be compared: 4$/
  const refundsNotComparedFact = /^Refunds that could not be compared: 5$/
  const facts = [refundsNotComparedFact, wentBack, stopped, heldBack, notAsked, noTransactionId, gaveUp, stoppedByAPause, didNotReach, notComparedFact]

  test.each([
    ['the ledger went back', { ...incomplete, ledgerWentBack: true }, [wentBack]],
    ['the walk stopped', { ...incomplete, walked: false, walkStoppedBy: 'the ledger answered 503' }, [stopped, /the ledger answered 503/]],
    ['the walk was held back', { ...incomplete, walkUntil: '900' }, [heldBack]],
    ['entries were not asked for', { ...incomplete, entriesNotAsked: 2 }, [notAsked, /could not be asked for again.*: 2$/]],
    ['entries have no transaction id', { ...whole, entriesWithoutATransactionId: true }, [noTransactionId]],
    ['the pass gave up in the walk', { ...incomplete, gaveUp: true, walked: false, walkUntil: null }, [gaveUp, didNotReach]],
    ['a pause stopped the pass in the walk', { ...incomplete, stopped: true, stopAskedByChange: 5, walked: false, walkUntil: null }, [stoppedByAPause, didNotReach]],
    ['a pass that was asked to stop ended whole', { ...whole, stopAskedByChange: 5 }, []],
    ['payments were not compared', { ...incomplete, notCompared: 4 }, [notComparedFact]],
    ['refunds were not compared', { ...incomplete, refundsNotCompared: 5 }, [refundsNotComparedFact]],
    ['nothing is wrong', whole, []],
    ['the walk never began', { ...incomplete, walked: false, walkFrom: null, walkUntil: null }, [didNotReach]],
    ['a pass that runs knows it already', { ...running, ledgerWentBack: true, asksFailed: 8 }, [wentBack, /The ledger did not answer the last 8 requests/]],
  ])('says in words what a person has to know: %s', async (_, listed, said) => {
    fakeRoutes({ ...routesOf(), [passesRoute]: passes(listed) })
    renderApp(page)

    const row = await passRow(/^1[23] /)
    for (const words of said) expect(row.getByText(words)).toBeInTheDocument()
    for (const words of facts.filter((fact) => !said.includes(fact))) expect(row.queryByText(words)).not.toBeInTheDocument()
  })

  test.each([
    ['no pass ran', passes(), [/No pass has run yet, so nothing is known about the ledger/]],
    ['the first pass still runs', passes(running), [/No pass has ended yet, so nothing is known about the ledger/]],
    [
      'a pass found nothing in what it read',
      passes(running, whole),
      [
        /Pass 12, which ended .*, found no difference in what it read/,
        /Payments: after 100 up to 240\. Refunds: after 20 up to 28\. Entries of the journal: from transaction 900 up to transaction 950\./,
        /what earlier passes left open, and at no other payment or refund/,
      ],
    ],
    ['old entries were not seen', passes({ ...whole, entriesWithoutATransactionId: true }), [/entries of before 0\.21\.0 that no walk sees/]],
    ['a pass did not look at everything', passes({ ...incomplete, walked: false }), [/Pass 12, the newest that ended, did not look at everything/]],
    ['every difference was accepted or cleared', passes(pass), [/Pass 12, the newest that ended, found differences\. Each was accepted or cleared since/]],
    ['the passes cannot be read', { status: 503 }, [/The passes could not be read, so it is not known whether one looked/]],
  ])('an empty list says what it means when %s', async (_, listed, said) => {
    fakeRoutes({ ...routesOf(), [openRoute]: findings(), [passesRoute]: listed })
    renderApp(page)

    const empty = await (await open()).findByText(said[0] ?? '')
    for (const words of said) expect(empty).toHaveTextContent(words)
  })

  test('marks a finding the newest pass that ended did not see, and not one a running pass has yet to reach', async () => {
    fakeRoutes({
      ...routesOf(),
      [passesRoute]: passes(running, pass),
      [openRoute]: findings(finding, { ...finding, findingId: 3, paymentId: 43, firstPassId: 2, lastPassId: 9 }),
    })
    renderApp(page)

    expect(await (await rowOf(/Payment 43/)).findByText('Pass 12, the newest that ended, did not see it')).toBeInTheDocument()
    expect((await rowOf(/Payment 41/)).queryByText(/did not see it/)).not.toBeInTheDocument()
  })

  test('shows what was accepted beside what a finding shows now', async () => {
    const settled = finding.paymentService.replace('PAID', 'SETTLED')
    fakeRoutes({ ...routesOf(), [openRoute]: findings({ ...finding, paymentService: settled, lastAction: acceptance }) })
    renderApp(page)

    const row = await rowOf(/Payment 41/)
    expect(row.getByText('Changed after it was accepted')).toBeInTheDocument()
    expect(row.getAllByText('Now')).toHaveLength(2)
    expect(row.getAllByText('Accepted')).toHaveLength(2)
    expect(row.getByText(settled)).toBeInTheDocument()
    expect(row.getByText(finding.paymentService)).toBeInTheDocument()
    expect(row.getAllByText(finding.ledger)).toHaveLength(2)
  })

  test('does not call a finding changed whose acceptance was withdrawn', async () => {
    fakeRoutes({ ...routesOf(), [openRoute]: findings({ ...finding, lastAction: { ...acceptance, action: 'WITHDRAW', paymentService: null, ledger: null } }) })
    renderApp(page)

    const row = await rowOf(/Payment 41/)
    expect(row.getByText(/Withdrawn by operator-kim/)).toBeInTheDocument()
    expect(row.queryByText('Changed after it was accepted')).not.toBeInTheDocument()
    expect(row.queryByText('Now')).not.toBeInTheDocument()
  })

  test('an operator accepts exactly what the page showed, only with a reason and evidence', async () => {
    const { received, change } = changingRoutes({ ...routesOf(), [acceptRoute]: { body: accepted } })
    const user = renderApp(page)

    await user.type(await screen.findByLabelText('Reason for finding 7'), 'Given back')
    expect(screen.getByRole('button', { name: 'Accept' })).toBeDisabled()
    await user.clear(screen.getByLabelText('Reason for finding 7'))
    change({ [openRoute]: findings(), [acceptedRoute]: findings(accepted) })
    await accepts(user)

    expect(await screen.findByRole('status')).toHaveTextContent('Finding 7 of payment 41 is accepted as it was shown.')
    expect(sentTo(received, acceptRoute).map(jsonBody)).toEqual([
      {
        reasonCode: 'CONFIRMED_WITH_THE_OTHER_SIDE',
        reason: 'Given back',
        reference: 'ADJ-7',
        paymentService: finding.paymentService,
        ledger: finding.ledger,
      },
    ])
    expect(await (await acceptedOnes()).findByRole('row', { name: /Payment 41/ })).toBeInTheDocument()
  })

  test('a finding that changed is read again and accepted only by a new reason and a new press', async () => {
    const { received, change } = changingRoutes({ ...routesOf(), [acceptRoute]: refusal(409, 'FINDING_CHANGED') })
    const user = renderApp(page)
    await screen.findByLabelText('Reason for finding 7')
    const now = { ...finding, paymentService: finding.paymentService.replace('PAID', 'SETTLED') }
    change({ [openRoute]: findings(now) })
    await accepts(user)

    const row = await rowOf(/SETTLED/)
    expect(await row.findByText(/This finding shows something else than what you accepted, so nothing was kept/)).toBeInTheDocument()
    expect(row.getByText(/What this finding shows changed while the page was open/)).toBeInTheDocument()
    expect(screen.getByLabelText('Reason for finding 7')).toHaveValue('')
    expect(screen.getByRole('button', { name: 'Accept' })).toBeDisabled()
    expect(sentTo(received, acceptRoute)).toHaveLength(1)

    change({ [acceptRoute]: { body: { ...now, state: 'ACCEPTED', lastAction: { ...acceptance, paymentService: now.paymentService } } } })
    await accepts(user)
    expect(await screen.findByRole('status')).toHaveTextContent('Finding 7 of payment 41 is accepted')
    expect(sentTo(received, acceptRoute).map(jsonBody)).toEqual([
      expect.objectContaining({ paymentService: finding.paymentService }),
      expect.objectContaining({ paymentService: now.paymentService }),
    ])
  })

  test.each([
    ['cleared', refusal(409, 'FINDING_CLEARED'), 'A later pass no longer found this difference'],
    ['not acceptable', refusal(409, 'FINDING_NOT_ACCEPTABLE', 'This payment was not compared.'), 'cannot be accepted yet, so nothing was kept. This payment was not compared.'],
    ['cut evidence', refusal(409, 'FINDING_EVIDENCE_CUT'), 'too long to be kept whole'],
    ['a role that may not', { status: 403 }, 'Your account may not do this, so nothing was kept.'],
    ['a service that is down', { status: 503, body: { status: 503, path: '/payment' } }, 'it is not known whether this was kept'],
    ['a lost answer', 'unreachable' as const, 'it is not known whether this was kept'],
  ])('says what a refusal means and sends nothing again: %s', async (_, reply, said) => {
    const received = fakeRoutes({ ...routesOf(), [acceptRoute]: reply })
    const user = renderApp(page)
    await accepts(user)

    expect(await screen.findByRole('alert')).toHaveTextContent(said)
    await waitFor(() => {
      expect(sentTo(received, openRoute).length).toBeGreaterThan(1)
    })
    expect(sentTo(received, acceptRoute)).toHaveLength(1)
    expect(screen.getByLabelText('Reason for finding 7')).toHaveValue(' Given back ')
  })

  test('says which difference stops payouts and who may accept it', async () => {
    fakeRoutes(routesOf())
    renderApp(page)

    expect(await screen.findByText(/the next settlement run stops the payouts of each merchant it names/)).toBeInTheDocument()
    expect(screen.getByText(/only an operator who is also a settlement manager accepts a difference of a payout/)).toBeInTheDocument()
  })

  test('a refusal stays on the page when the finding moved to the accepted ones or left the lists', async () => {
    const { change } = changingRoutes({ ...routesOf(), [acceptRoute]: refusal(409, 'FINDING_ALREADY_ACCEPTED') })
    const user = renderApp(page)
    await screen.findByLabelText('Reason for finding 7')
    change({ [openRoute]: findings(), [acceptedRoute]: findings(accepted) })
    await accepts(user)

    const row = within(await (await acceptedOnes()).findByRole('row', { name: /Payment 41/ }))
    expect(row.getByRole('alert')).toHaveTextContent('This finding is already accepted as it is now')

    change({ [acceptedRoute]: findings(), [withdrawRoute]: refusal(409, 'FINDING_CLEARED') })
    await user.type(screen.getByLabelText('Reason for the acceptance of finding 7'), 'By mistake')
    await user.click(screen.getByRole('button', { name: 'Withdraw' }))
    await waitFor(() => {
      expect(screen.queryByRole('row', { name: /Payment 41/ })).not.toBeInTheDocument()
    })
    expect(screen.getByRole('alert')).toHaveTextContent('Finding 7 of payment 41: A later pass no longer found this difference')
  })

  test('an operator withdraws an acceptance with a reason', async () => {
    const { received } = changingRoutes({
      ...routesOf(),
      [openRoute]: findings(),
      [acceptedRoute]: findings(accepted),
      [withdrawRoute]: { body: { ...finding, lastAction: { ...acceptance, action: 'WITHDRAW' } } },
    })
    const user = renderApp(page)

    const withdraw = await screen.findByRole('button', { name: 'Withdraw' })
    expect(withdraw).toBeDisabled()
    await user.type(screen.getByLabelText('Reason for the acceptance of finding 7'), 'By mistake')
    await user.click(withdraw)
    expect(await screen.findByRole('status')).toHaveTextContent('The acceptance of finding 7 of payment 41 is withdrawn, and the alert counts it again.')
    expect(sentTo(received, withdrawRoute).map(jsonBody)).toEqual([{ reasonCode: 'CONFIRMED_WITH_THE_OTHER_SIDE', reason: 'By mistake' }])
  })

  test('sends one request while the answer is awaited', async () => {
    const held = heldReply()
    const received = fakeRoutes({ ...routesOf(), [acceptRoute]: held.reply })
    const user = renderApp(page)
    await accepts(user)

    expect(screen.getByRole('button', { name: 'Accept' })).toBeDisabled()
    await user.click(screen.getByRole('button', { name: 'Accept' }))
    held.release({ body: accepted })
    expect(await screen.findByRole('status')).toBeInTheDocument()
    expect(sentTo(received, acceptRoute)).toHaveLength(1)
  })

  test('shows every action on a finding with what was accepted', async () => {
    fakeRoutes({ ...routesOf('VIEWER'), [actionsRoute]: { body: { actions: [{ ...acceptance, staff: null }], nextBefore: null } } })
    const user = renderApp(page)
    await user.click(await screen.findByRole('button', { name: 'Show history' }))

    const taken = await screen.findByText(/Accepted by a staff member who is not named: .*Given back, evidence ADJ-7/)
    expect(taken).toHaveTextContent(`payment-service: ${finding.paymentService}`)
    expect(taken).toHaveTextContent(`Ledger: ${finding.ledger}`)
  })

  test('pages each list by its own mark, and judges the findings by the newest passes', async () => {
    fakeRoutes({
      ...routesOf(),
      [stillOpenRoute]: { body: { findings: [{ ...finding, findingId: 5, paymentId: 45, state: 'STILL_OPEN' }], nextBefore: 5 } },
      [`${stillOpenRoute}&before=5`]: findings({ ...finding, findingId: 2, paymentId: 42, state: 'STILL_OPEN' }),
      [passesRoute]: { body: { passes: [pass], nextBefore: 12 } },
      [`${passesRoute}?before=12`]: passes({ ...pass, passId: 11 }),
    })
    const user = renderApp(page)

    await user.click(within(await screen.findByRole('navigation', { name: 'Pages of the passes' })).getByRole('button', { name: 'Older' }))
    expect(await passRow(/^11 /)).toBeDefined()
    await user.click(within(screen.getByRole('navigation', { name: 'Pages of the ones that have not ended' })).getByRole('button', { name: 'Older' }))
    expect(await (await region('Not ended')).findByRole('row', { name: /Payment 42/ })).toBeInTheDocument()
    expect(await rowOf(/Payment 41/)).toBeDefined()
    expect(screen.queryByText(/did not see it/)).not.toBeInTheDocument()
  })
})
