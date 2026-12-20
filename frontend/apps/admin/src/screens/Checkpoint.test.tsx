import { fakeServer, heldReply, jsonBody, type ReceivedRequest, type Reply } from '@jaypay/api/testing'
import { cleanup, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, test } from 'vitest'
import { renderApp, signedInAs } from '../test/render'

const checkpointRoute = 'GET /api/money/ledger/bank-balance/checkpoint'
const approvalRoute = 'POST /api/money/ledger/bank-balance/checkpoints/candidates/31/approval'
const dispositionRoute = 'POST /api/money/ledger/bank-balance/checkpoints/repairs/12/disposition'
const restartRoute = 'POST /api/money/ledger/bank-balance/checkpoints/restart'
const eventsRoute = 'POST /api/money/ledger/bank-balance/integrity-findings/events'
const endRoute = 'POST /api/money/ledger/bank-balance/coverage-obligations/44/end'

const sums = (openings: number) => ({ openings, remittances: -200, payouts: -300, other: 0, rechargesHeld: 50, entries: 9, lines: 18 })

const read = (ordinal: number, openings: number) => ({
  ordinal,
  summed: sums(openings),
  complete: true,
  scanFinished: true,
  linesNotOfTheirEntry: 0,
  linesUnseen: 0,
  findingsUnsettled: 0,
  failure: null,
  readAt: '2026-12-19T01:00:00.000Z',
})

const quarantined = {
  revision: 7,
  eligibility: 'SUM_MISMATCH',
  trusted: false,
  blockers: ['QUARANTINED', 'CANDIDATE_WAITS_FOR_APPROVAL'],
  facts: {
    historyStopped: null,
    quarantinedFromCheckpointId: 5,
    linesUnseen: 0,
    findingsUnsettled: 0,
    readsDiffer: false,
    candidateConfirmed: true,
    headStanding: 'VERIFIED',
    verificationOwedForCheckpointId: null,
  },
  head: { checkpointId: 5, origin: 'STEP', watermark: '900', cutOff: '2026-12-18T15:00:00.000Z', summed: sums(1000) },
  repair: {
    repairId: 12,
    state: 'CONFIRMED',
    quarantinedFromCheckpointId: 5,
    scope: 'ROOT',
    scopeReason: 'NOTHING_FOUND',
    earliestInvalidCheckpointId: null,
    cursorCheckpointId: null,
    lastFailure: null,
    startedAt: '2026-12-19T00:00:00.000Z',
    changedAt: '2026-12-19T01:00:00.000Z',
    readsKept: 2,
    reads: [read(1, 1100), read(2, 1100)],
    candidate: { candidateId: 31, summed: sums(1100), pendingRevision: 2, confirmedAt: '2026-12-19T01:00:00.000Z' },
  },
  worksOpen: 0,
  findings: [],
  nextBefore: null,
}

const differing = {
  ...quarantined,
  revision: 8,
  blockers: ['READS_DIFFER', 'QUARANTINED'],
  facts: { ...quarantined.facts, readsDiffer: true, candidateConfirmed: false },
  repair: { ...quarantined.repair, state: 'READS_DIFFER', reads: [read(1, 1100), read(2, 1200)], candidate: null },
}

const stopped = {
  ...quarantined,
  revision: 9,
  eligibility: 'WATERMARK_REGRESSED',
  blockers: ['HISTORY_STOPPED', 'FINDINGS_UNSETTLED'],
  facts: { ...quarantined.facts, historyStopped: 'WATERMARK_REGRESSED', findingsUnsettled: 1, quarantinedFromCheckpointId: null, candidateConfirmed: false },
  repair: null,
  findings: [
    {
      findingId: 61,
      lineId: 600,
      entryKey: 'payout-1',
      accountType: 'BANK',
      amount: -300,
      foundBy: 'compare-bank-balance',
      foundAt: '2026-12-19T02:00:00.000Z',
      settled: false,
      events: [],
    },
  ],
  worksOpen: 1,
}

const worksRoute = 'GET /api/money/ledger/bank-balance/checkpoint/works?size=50'

const abandoned = (id: number) => ({
  work: 'COVERAGE',
  id,
  reason: 'ABANDONED_HISTORY',
  generationId: 2,
  firstDay: '2026-12-01',
  nextDay: '2026-12-03',
  lastDay: null,
  since: '2026-12-19T02:00:00.000Z',
})

const owed44 = { body: { works: [abandoned(44)], nextAfter: null, total: 1 } }

const others = {
  'GET /api/banking/banking/statement-reconciliation/differences': { body: { differences: [], nextBefore: null } },
  'GET /api/banking/banking/statement-reconciliation/runs': { body: { runs: [], nextBefore: null } },
  'GET /api/money/ledger/bank-balance/comparisons': { body: { comparisons: [], nextBefore: null } },
  'GET /api/money/ledger/bank-balance/differences': { body: { differences: [], nextBefore: null } },
  [worksRoute]: { body: { works: [], nextAfter: null, total: 0 } },
}

type Answer = Reply | Promise<Reply>

function serve(role: 'ADMIN' | 'OPERATOR' | 'VIEWER', routes: Record<string, Answer | (() => Answer)>) {
  const all: Record<string, Answer | (() => Answer)> = { ...signedInAs(role), ...others, ...routes }
  return fakeServer((request) => {
    const answer = all[`${request.method} ${request.url}`]
    return typeof answer === 'function' ? answer() : (answer ?? { status: 404 })
  })
}

const uuid = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/

function sentTo(received: ReceivedRequest[], route: string) {
  const { requestId, ...body } = jsonBody(received.find((request) => `${request.method} ${request.url}` === route)) as { requestId: string }
  expect(requestId).toMatch(uuid)
  return body
}

function answers<T>(...replies: T[]) {
  let next = 0
  return () => replies[Math.min(next++, replies.length - 1)] as T
}

describe('the checkpoint of the bank balance', () => {
  test('shows what keeps it from being trusted and the head, each read and the candidate by category, and a viewer takes no step', async () => {
    serve('VIEWER', { [checkpointRoute]: { body: quarantined } })
    renderApp('/bank-statement')

    expect(await screen.findByText('Quarantined: its sums did not match the ledger')).toBeInTheDocument()
    const blockers = within(screen.getByRole('list', { name: 'What keeps it from being trusted' }))
    expect(blockers.getByText('A confirmed candidate waits for an operator to approve it.')).toBeInTheDocument()
    const openings = within(screen.getByRole('row', { name: /^Openings/ }))
    expect(openings.getByText('₩1,000')).toBeInTheDocument()
    expect(openings.getAllByText('₩1,100')).toHaveLength(3)
    expect(screen.getByText(/Repair 12 is confirmed, from the root/)).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Approve the candidate' })).not.toBeInTheDocument()
  })

  test('an operator approves the candidate with a reason on the revision they read', async () => {
    const received = serve('OPERATOR', {
      [checkpointRoute]: answers({ body: quarantined }, { body: { ...quarantined, revision: 8, blockers: [], repair: null } }),
      [approvalRoute]: { body: { action: 'APPROVE_CANDIDATE', candidateId: 31, eligibility: 'UNVERIFIED', recountWorkId: null, replacedCheckpointId: 5 } },
    })
    renderApp('/bank-statement')
    const user = userEvent.setup()

    const approve = await screen.findByRole('button', { name: 'Approve the candidate' })
    expect(approve).toBeDisabled()
    await user.type(screen.getByLabelText('Reason for candidate 31'), ' Both reads agree ')
    await user.click(approve)

    expect(await screen.findByRole('status')).toHaveTextContent('Approve the candidate was taken.')
    expect(sentTo(received, approvalRoute)).toEqual({ revision: 7, reason: 'Both reads agree' })
    expect(await screen.findByText('No repair is open.')).toBeInTheDocument()
  })

  test('an operator does not see the steps of an admin', async () => {
    serve('OPERATOR', { [checkpointRoute]: { body: stopped }, [worksRoute]: owed44 })
    renderApp('/bank-statement')

    expect(await screen.findByText('History stopped: the ledger went back past the checkpoint')).toBeInTheDocument()
    expect(await screen.findByText('coverage 44')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Restart the history' })).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Record the event' })).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'End the obligation' })).not.toBeInTheDocument()
  })

  test('a step refused because the state moved shows the state again and a new step sends a new request id', async () => {
    const received = serve('OPERATOR', {
      [checkpointRoute]: answers({ body: quarantined }, { body: { ...quarantined, revision: 9 } }),
      [approvalRoute]: answers(
        { status: 409, body: { error: 'STATE_MOVED', message: 'The state moved.' } },
        { body: { action: 'APPROVE_CANDIDATE', candidateId: 31, eligibility: 'UNVERIFIED', recountWorkId: null, replacedCheckpointId: 5 } },
      ),
    })
    renderApp('/bank-statement')
    const user = userEvent.setup()

    await user.type(await screen.findByLabelText('Reason for candidate 31'), 'Both reads agree')
    await user.click(screen.getByRole('button', { name: 'Approve the candidate' }))
    expect(await screen.findByRole('alert')).toHaveTextContent('The state moved since you read it.')

    expect(await screen.findByLabelText('Reason for candidate 31')).toHaveValue('')
    await user.type(screen.getByLabelText('Reason for candidate 31'), 'Both reads still agree')
    await user.click(screen.getByRole('button', { name: 'Approve the candidate' }))
    expect(await screen.findByRole('status')).toHaveTextContent('Approve the candidate was taken.')
    const sent = received.filter((request) => `${request.method} ${request.url}` === approvalRoute).map((request) => jsonBody(request) as { requestId: string; revision: number })
    expect(sent.map((body) => body.revision)).toEqual([7, 9])
    expect(sent[0]?.requestId).not.toEqual(sent[1]?.requestId)
  })

  test('a step whose answer was lost is sent again with the same request and body', async () => {
    const received = serve('OPERATOR', {
      [checkpointRoute]: { body: quarantined },
      [approvalRoute]: answers(
        { status: 502 },
        { body: { action: 'APPROVE_CANDIDATE', candidateId: 31, eligibility: 'UNVERIFIED', recountWorkId: null, replacedCheckpointId: 5 } },
      ),
    })
    renderApp('/bank-statement')
    const user = userEvent.setup()

    await user.type(await screen.findByLabelText('Reason for candidate 31'), 'Both reads agree')
    await user.click(screen.getByRole('button', { name: 'Approve the candidate' }))
    expect(await screen.findByRole('alert')).toHaveTextContent('The answer was lost.')
    expect(screen.getByLabelText('Reason for candidate 31')).toBeDisabled()

    await user.click(screen.getByRole('button', { name: 'Approve the candidate again' }))
    expect(await screen.findByRole('status')).toHaveTextContent('Approve the candidate was taken.')
    const sent = received.filter((request) => `${request.method} ${request.url}` === approvalRoute).map((request) => jsonBody(request))
    expect(sent).toHaveLength(2)
    expect(sent[1]).toEqual(sent[0])
  })

  test('a step refused as busy is sent again with the same request and body', async () => {
    const received = serve('OPERATOR', {
      [checkpointRoute]: { body: quarantined },
      [approvalRoute]: answers(
        { status: 503, body: { error: 'CHECKPOINT_BUSY', message: 'A comparison holds the checkpoint.' } },
        { body: { action: 'APPROVE_CANDIDATE', candidateId: 31, eligibility: 'UNVERIFIED', recountWorkId: null, replacedCheckpointId: 5 } },
      ),
    })
    renderApp('/bank-statement')
    const user = userEvent.setup()

    await user.type(await screen.findByLabelText('Reason for candidate 31'), 'Both reads agree')
    await user.click(screen.getByRole('button', { name: 'Approve the candidate' }))
    expect(await screen.findByRole('alert')).toHaveTextContent('A comparison held the checkpoint.')
    expect(screen.getByLabelText('Reason for candidate 31')).toBeDisabled()

    await user.click(screen.getByRole('button', { name: 'Approve the candidate again' }))
    expect(await screen.findByRole('status')).toHaveTextContent('Approve the candidate was taken.')
    const sent = received.filter((request) => `${request.method} ${request.url}` === approvalRoute).map((request) => jsonBody(request))
    expect(sent).toHaveLength(2)
    expect(sent[1]).toEqual(sent[0])
  })

  test('a draft belongs to the state it was written on and is dropped when the state is read again with another revision', async () => {
    serve('OPERATOR', {
      [checkpointRoute]: answers({ body: quarantined }, { body: { ...quarantined, revision: 8 } }),
      'GET /api/money/ledger/bank-balance/differences': {
        body: { differences: [{ differenceId: 4, day: '2026-12-04', amount: 100, state: 'OPEN', resolution: null, closedByDay: null, foundAt: '2026-12-05T21:00:00.000Z', resolvedAt: null }], nextBefore: null },
      },
      'POST /api/money/ledger/bank-balance/differences/4/investigate': {
        body: { differenceId: 4, day: '2026-12-04', amount: 100, state: 'INVESTIGATING', resolution: null, closedByDay: null, foundAt: '2026-12-05T21:00:00.000Z', resolvedAt: null },
      },
    })
    renderApp('/bank-statement')
    const user = userEvent.setup()

    await user.type(await screen.findByLabelText('Reason for candidate 31'), 'Both reads agree')
    await user.type(screen.getByLabelText('Reason for balance difference 4'), 'Asked the bank')
    await user.click(screen.getByRole('button', { name: 'Investigate' }))
    await screen.findByRole('status')
    await waitFor(() => {
      expect(screen.getByLabelText('Reason for candidate 31')).toHaveValue('')
    })
    expect(screen.getByRole('button', { name: 'Approve the candidate' })).toBeDisabled()
  })

  test('a step whose answer was lost is kept while another page of findings is read, and sent again as it was', async () => {
    const received = serve('ADMIN', {
      [checkpointRoute]: { body: { ...stopped, nextBefore: 61 } },
      [`${checkpointRoute}?before=61`]: { body: { ...stopped, findings: [] } },
      [eventsRoute]: answers({ status: 502 }, { body: { action: 'RECORD_FINDING_EVENTS' } }),
    })
    renderApp('/bank-statement')
    const user = userEvent.setup()

    await user.click(await screen.findByLabelText('Choose finding 61'))
    await user.type(screen.getByLabelText('Where the incident is tracked'), 'INC-42')
    await user.type(screen.getByLabelText('Reason for the findings'), 'Under investigation')
    await user.click(screen.getByRole('button', { name: 'Record the event' }))
    expect(await screen.findByRole('alert')).toHaveTextContent('The answer was lost.')
    expect(screen.getByRole('button', { name: 'Restart the history' })).toBeDisabled()

    await user.click(within(screen.getByRole('navigation', { name: 'Pages of the integrity findings' })).getByRole('button', { name: 'Older' }))
    expect(await screen.findByText('No line was found changed after it was posted.')).toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: 'Record the event again' }))
    await screen.findByText('Record the event was taken.')
    const sent = received.filter((request) => `${request.method} ${request.url}` === eventsRoute).map((request) => jsonBody(request))
    expect(sent).toHaveLength(2)
    expect(sent[1]).toEqual(sent[0])
  })

  test('choosing findings on one page is dropped on another page', async () => {
    const other = { ...stopped.findings[0], findingId: 60, entryKey: 'payout-0' }
    const received = serve('ADMIN', {
      [checkpointRoute]: { body: { ...stopped, nextBefore: 61 } },
      [`${checkpointRoute}?before=61`]: { body: { ...stopped, findings: [other] } },
      [eventsRoute]: { body: { action: 'RECORD_FINDING_EVENTS' } },
    })
    renderApp('/bank-statement')
    const user = userEvent.setup()

    await user.click(await screen.findByLabelText('Choose finding 61'))
    await user.click(within(screen.getByRole('navigation', { name: 'Pages of the integrity findings' })).getByRole('button', { name: 'Older' }))
    await user.click(await screen.findByLabelText('Choose finding 60'))
    await user.type(screen.getByLabelText('Where the incident is tracked'), 'INC-42')
    await user.type(screen.getByLabelText('Reason for the findings'), 'Under investigation')
    await user.click(screen.getByRole('button', { name: 'Record the event' }))
    await screen.findByText('Record the event was taken.')
    expect(sentTo(received, eventsRoute)).toMatchObject({ findingIds: [60] })
  })

  test('findings cannot be chosen while the next page is read, and a moved state drops the choice', async () => {
    const pending = heldReply()
    const received = serve('ADMIN', {
      [checkpointRoute]: answers({ body: { ...stopped, nextBefore: 61 } }, { body: { ...stopped, revision: 10, nextBefore: 61 } }),
      [`${checkpointRoute}?before=61`]: () => pending.reply,
      [eventsRoute]: { status: 409, body: { error: 'STATE_MOVED', message: 'The state moved.' } },
    })
    renderApp('/bank-statement')
    const user = userEvent.setup()

    await user.click(await screen.findByLabelText('Choose finding 61'))
    await user.type(screen.getByLabelText('Where the incident is tracked'), 'INC-42')
    await user.type(screen.getByLabelText('Reason for the findings'), 'Under investigation')
    await user.click(screen.getByRole('button', { name: 'Record the event' }))
    expect(await screen.findByLabelText('Choose finding 61')).not.toBeChecked()
    expect(sentTo(received, eventsRoute)).toMatchObject({ revision: 9, findingIds: [61] })

    await user.click(within(screen.getByRole('navigation', { name: 'Pages of the integrity findings' })).getByRole('button', { name: 'Older' }))
    expect(screen.queryByLabelText('Choose finding 61')).not.toBeInTheDocument()
    pending.release({ body: { ...stopped, revision: 10, findings: [] } })
  })

  test('a sum outside the safe integers is refused, not rounded', async () => {
    serve('VIEWER', { [checkpointRoute]: { text: JSON.stringify(quarantined).replace('"openings":1100', '"openings":9007199254740993') } })
    renderApp('/bank-statement')

    expect(await screen.findByText(/The response was not in the expected format/)).toBeInTheDocument()
  })

  test('the findings of a step whose answer was lost stay chosen and cannot be changed', async () => {
    serve('ADMIN', { [checkpointRoute]: { body: stopped }, [eventsRoute]: { status: 502 } })
    renderApp('/bank-statement')
    const user = userEvent.setup()

    await user.click(await screen.findByLabelText('Choose finding 61'))
    await user.type(screen.getByLabelText('Where the incident is tracked'), 'INC-42')
    await user.type(screen.getByLabelText('Reason for the findings'), 'Under investigation')
    await user.click(screen.getByRole('button', { name: 'Record the event' }))
    expect(await screen.findByRole('alert')).toHaveTextContent('The answer was lost.')
    expect(screen.getByLabelText('Choose finding 61')).toBeChecked()
    expect(screen.getByLabelText('Choose finding 61')).toBeDisabled()
  })

  test('a refusal stays on the screen after the state is read again', async () => {
    serve('OPERATOR', {
      [checkpointRoute]: answers({ body: quarantined }, { body: { ...quarantined, revision: 8, blockers: ['QUARANTINED'], repair: { ...quarantined.repair, candidate: null } } }),
      [approvalRoute]: { status: 409, body: { error: 'STATE_MOVED', message: 'The state moved.' } },
    })
    renderApp('/bank-statement')
    const user = userEvent.setup()

    await user.type(await screen.findByLabelText('Reason for candidate 31'), 'Both reads agree')
    await user.click(screen.getByRole('button', { name: 'Approve the candidate' }))
    await waitFor(() => {
      expect(screen.queryByLabelText('Reason for candidate 31')).not.toBeInTheDocument()
    })
    expect(screen.getByRole('alert')).toHaveTextContent('Approve the candidate was refused: The state moved since you read it.')
  })

  test('an amount of a finding outside the safe integers is refused, not rounded', async () => {
    serve('VIEWER', { [checkpointRoute]: { text: JSON.stringify(stopped).replace('"amount":-300', '"amount":-9007199254740993') } })
    renderApp('/bank-statement')

    expect(await screen.findByText(/The response was not in the expected format/)).toBeInTheDocument()
  })

  test('a step lost after the person came back is offered again on the screen they came back to, with the same request', async () => {
    const first = heldReply()
    const received = serve('OPERATOR', {
      [checkpointRoute]: { body: quarantined },
      [approvalRoute]: answers<Answer>(first.reply, {
        body: { action: 'APPROVE_CANDIDATE', candidateId: 31, eligibility: 'UNVERIFIED', recountWorkId: null, replacedCheckpointId: 5 },
      }),
    })
    renderApp('/bank-statement')
    const user = userEvent.setup()
    await user.type(await screen.findByLabelText('Reason for candidate 31'), 'Both reads agree')
    await user.click(screen.getByRole('button', { name: 'Approve the candidate' }))
    await waitFor(() => {
      expect(received.filter((request) => `${request.method} ${request.url}` === approvalRoute)).toHaveLength(1)
    })

    cleanup()
    signedInAs('OPERATOR')
    renderApp('/bank-statement')
    expect(await screen.findByLabelText('Reason for candidate 31')).toBeDisabled()
    expect(screen.queryByRole('button', { name: 'Approve the candidate again' })).not.toBeInTheDocument()
    first.release({ status: 502 })
    await user.click(await screen.findByRole('button', { name: 'Approve the candidate again' }))
    await screen.findByText('Approve the candidate was taken.')
    const sent = received.filter((request) => `${request.method} ${request.url}` === approvalRoute).map((request) => jsonBody(request))
    expect(sent).toHaveLength(2)
    expect(sent[1]).toEqual(sent[0])
  })

  test('a step answered after the person came back frees the screen they came back to', async () => {
    const first = heldReply()
    const approved = { body: { action: 'APPROVE_CANDIDATE', candidateId: 31, eligibility: 'UNVERIFIED', recountWorkId: null, replacedCheckpointId: 5 } }
    const received = serve('OPERATOR', {
      [checkpointRoute]: { body: quarantined },
      [approvalRoute]: answers<Answer>(first.reply),
    })
    renderApp('/bank-statement')
    const user = userEvent.setup()
    await user.type(await screen.findByLabelText('Reason for candidate 31'), 'Both reads agree')
    await user.click(screen.getByRole('button', { name: 'Approve the candidate' }))
    await waitFor(() => {
      expect(received.filter((request) => `${request.method} ${request.url}` === approvalRoute)).toHaveLength(1)
    })

    cleanup()
    signedInAs('OPERATOR')
    renderApp('/bank-statement')
    expect(await screen.findByLabelText('Reason for candidate 31')).toBeDisabled()
    first.release(approved)
    await waitFor(() => {
      expect(screen.getByLabelText('Reason for candidate 31')).toBeEnabled()
    })
    expect(screen.queryByRole('button', { name: 'Approve the candidate again' })).not.toBeInTheDocument()
  })

  test('a step sent again and turned away by a busy service is kept with the same request', async () => {
    const received = serve('OPERATOR', {
      [checkpointRoute]: { body: quarantined },
      [approvalRoute]: answers<Answer>(
        { status: 502 },
        { status: 503, body: { error: 'SERVICE_BUSY', message: 'The service is busy.' } },
        { body: { action: 'APPROVE_CANDIDATE', candidateId: 31, eligibility: 'UNVERIFIED', recountWorkId: null, replacedCheckpointId: 5 } },
      ),
    })
    renderApp('/bank-statement')
    const user = userEvent.setup()
    await user.type(await screen.findByLabelText('Reason for candidate 31'), 'Both reads agree')
    await user.click(screen.getByRole('button', { name: 'Approve the candidate' }))
    await user.click(await screen.findByRole('button', { name: 'Approve the candidate again' }))
    expect(await screen.findByText(/The service was busy\./)).toBeInTheDocument()
    expect(screen.queryByText(/was refused/)).not.toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: 'Approve the candidate again' }))
    await screen.findByText('Approve the candidate was taken.')
    const sent = received.filter((request) => `${request.method} ${request.url}` === approvalRoute).map((request) => jsonBody(request))
    expect(sent).toHaveLength(3)
    expect(sent[2]).toEqual(sent[0])
  })

  test('a step whose answer was lost is kept when the person leaves the screen and comes back', async () => {
    const received = serve('OPERATOR', {
      [checkpointRoute]: { body: quarantined },
      [approvalRoute]: answers(
        { status: 502 },
        { body: { action: 'APPROVE_CANDIDATE', candidateId: 31, eligibility: 'UNVERIFIED', recountWorkId: null, replacedCheckpointId: 5 } },
      ),
    })
    renderApp('/bank-statement')
    const user = userEvent.setup()
    await user.type(await screen.findByLabelText('Reason for candidate 31'), 'Both reads agree')
    await user.click(screen.getByRole('button', { name: 'Approve the candidate' }))
    expect(await screen.findByRole('alert')).toHaveTextContent('The answer was lost.')

    cleanup()
    signedInAs('OPERATOR')
    renderApp('/bank-statement')
    await user.click(await screen.findByRole('button', { name: 'Approve the candidate again' }))
    expect(await screen.findByRole('status')).toHaveTextContent('Approve the candidate was taken.')
    const sent = received.filter((request) => `${request.method} ${request.url}` === approvalRoute).map((request) => jsonBody(request))
    expect(sent).toHaveLength(2)
    expect(sent[1]).toEqual(sent[0])
  })

  test('changing the event of findings clears what was written for the other event', async () => {
    serve('ADMIN', { [checkpointRoute]: { body: stopped } })
    renderApp('/bank-statement')
    const user = userEvent.setup()

    await user.type(await screen.findByLabelText('Where the incident is tracked'), 'INC-42')
    await user.selectOptions(screen.getByLabelText('Event'), 'ACCEPTED_AS_POSTED')
    expect(screen.getByLabelText('Explanation')).toHaveValue('')
  })

  test('an admin disposes of reads that differ with what they found', async () => {
    const received = serve('ADMIN', {
      [checkpointRoute]: { body: differing },
      [dispositionRoute]: { body: { action: 'DISPOSE_READS' } },
    })
    renderApp('/bank-statement')
    const user = userEvent.setup()

    await user.type(await screen.findByLabelText('What you found'), 'A late line moved between the reads')
    await user.type(screen.getByLabelText('Reason for repair 12'), 'Read again from the root')
    await user.click(screen.getByRole('button', { name: 'Dispose of the reads' }))

    expect(await screen.findByRole('status')).toHaveTextContent('Dispose of the reads was taken.')
    expect(sentTo(received, dispositionRoute)).toEqual({
      revision: 8,
      reason: 'Read again from the root',
      disposition: 'A late line moved between the reads',
    })
  })

  test('an obligation on a later page of the owed work is ended from that page', async () => {
    const received = serve('ADMIN', {
      [checkpointRoute]: { body: { ...stopped, worksOpen: 2 } },
      [worksRoute]: { body: { works: [{ ...abandoned(43), reason: 'REPLACED' }], nextAfter: '1766109600000000.COVERAGE-43', total: 2 } },
      [`${worksRoute}&after=1766109600000000.COVERAGE-43`]: owed44,
      [endRoute]: { body: { action: 'END_OBLIGATION' } },
    })
    renderApp('/bank-statement')
    const user = userEvent.setup()

    expect(await screen.findByText('Owed work, 2 open')).toBeInTheDocument()
    expect(await screen.findByText('coverage 43')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'End the obligation' })).not.toBeInTheDocument()
    await user.click(within(screen.getByRole('navigation', { name: 'Pages of the owed work' })).getByRole('button', { name: 'Next' }))
    await user.type(await screen.findByLabelText('Reason for obligation 44'), 'The old generation is gone')
    await user.click(screen.getByRole('button', { name: 'End the obligation' }))
    await screen.findByText('End the obligation was taken.')
    expect(sentTo(received, endRoute)).toEqual({ revision: 9, reason: 'The old generation is gone' })
  })

  test('the count of owed work comes from the same read as its rows', async () => {
    serve('VIEWER', {
      [checkpointRoute]: { body: { ...stopped, worksOpen: 1 } },
      [worksRoute]: { body: { works: [], nextAfter: null, total: 0 } },
    })
    renderApp('/bank-statement')

    expect(await screen.findByText('No coverage, revision or recount is owed.')).toBeInTheDocument()
    expect(screen.getByText('Owed work, 0 open')).toBeInTheDocument()
  })

  test('a page of owed work left empty says that earlier pages still hold work, not that nothing is owed', async () => {
    serve('VIEWER', {
      [checkpointRoute]: { body: { ...stopped, worksOpen: 1 } },
      [worksRoute]: { body: { works: [abandoned(43)], nextAfter: '1766109600000000.COVERAGE-43', total: 1 } },
      [`${worksRoute}&after=1766109600000000.COVERAGE-43`]: { body: { works: [], nextAfter: null, total: 1 } },
    })
    renderApp('/bank-statement')
    const user = userEvent.setup()

    await screen.findByText('coverage 43')
    await user.click(within(screen.getByRole('navigation', { name: 'Pages of the owed work' })).getByRole('button', { name: 'Next' }))
    expect(await screen.findByText('No open work is on this page. Open in all: 1.')).toBeInTheDocument()
    expect(screen.getByText('Owed work, 1 open')).toBeInTheDocument()
    expect(screen.queryByText('No coverage, revision or recount is owed.')).not.toBeInTheDocument()
    await user.click(within(screen.getByRole('navigation', { name: 'Pages of the owed work' })).getByRole('button', { name: 'Oldest' }))
    expect(await screen.findByText('coverage 43')).toBeInTheDocument()
  })

  test('an admin restarts a stopped history, reports a finding and ends an obligation of an abandoned history', async () => {
    const received = serve('ADMIN', {
      [checkpointRoute]: { body: stopped },
      [worksRoute]: owed44,
      [restartRoute]: { body: { action: 'RESTART_HISTORY' } },
      [eventsRoute]: { body: { action: 'RECORD_FINDING_EVENTS' } },
      [endRoute]: { body: { action: 'END_OBLIGATION' } },
    })
    renderApp('/bank-statement')
    const user = userEvent.setup()

    await user.type(await screen.findByLabelText('Reason for the restart'), 'The database was restored')
    await user.click(screen.getByRole('button', { name: 'Restart the history' }))
    expect(await screen.findByRole('status')).toHaveTextContent('Restart the history was taken.')
    expect(sentTo(received, restartRoute)).toEqual({
      revision: 9,
      reason: 'The database was restored',
    })

    await user.click(screen.getByLabelText('Choose finding 61'))
    await user.type(screen.getByLabelText('Where the incident is tracked'), 'INC-42')
    await user.type(screen.getByLabelText('Reason for the findings'), 'Under investigation')
    await user.click(screen.getByRole('button', { name: 'Record the event' }))
    await screen.findByText('Record the event was taken.')
    expect(sentTo(received, eventsRoute)).toEqual({
      revision: 9,
      reason: 'Under investigation',
      findingIds: [61],
      event: 'REPORTED',
      trackedAt: 'INC-42',
    })

    await user.type(screen.getByLabelText('Reason for obligation 44'), 'The old generation is gone')
    await user.click(screen.getByRole('button', { name: 'End the obligation' }))
    await screen.findByText('End the obligation was taken.')
    expect(sentTo(received, endRoute)).toEqual({
      revision: 9,
      reason: 'The old generation is gone',
    })
  })
})
