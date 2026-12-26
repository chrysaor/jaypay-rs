import { fakeRoutes, fakeServer, heldReply, jsonBody, type ReceivedRequest, type Reply } from '@jaypay/api/testing'
import { screen, waitFor, within } from '@testing-library/react'
import { describe, expect, test } from 'vitest'
import { region, renderApp, signedInAs, type TestRole } from '../test/render'

const base = '/api/remittance/remittance'
const openRoute = `GET ${base}/ledger-findings?state=open`
const acceptedRoute = `GET ${base}/ledger-findings?state=accepted`
const notComparedRoute = `GET ${base}/ledger-findings?state=not-compared`
const passesRoute = `GET ${base}/ledger-passes`
const acceptRoute = `POST ${base}/ledger-findings/7/accept`
const withdrawRoute = `POST ${base}/ledger-findings/7/withdraw`
const actionsRoute = `GET ${base}/ledger-findings/7/actions`

const finding = {
  findingId: 7,
  namedId: 'r-7',
  kind: 'MISSING',
  state: 'OPEN',
  passesSeen: 3,
  firstPassId: 10,
  lastPassId: 12,
  firstSeenAt: '2026-12-22T01:00:00.000Z',
  lastSeenAt: '2026-12-22T03:00:00.000Z',
  remittanceService: 'COMPLETED, member 1 to member 2, amount 600',
  ledger: 'NOTHING',
  clearedPassId: null,
  clearedAt: null,
  lastAction: null,
}

const acceptance = {
  actionId: 4,
  action: 'ACCEPT',
  staff: 'operator-kim',
  reasonCode: 'SYSTEM_FAULT',
  reason: 'Settled by hand',
  reference: 'INC-7',
  remittanceService: finding.remittanceService,
  ledger: finding.ledger,
  actedAt: '2026-12-22T04:00:00.000Z',
}

const accepted = { ...finding, state: 'ACCEPTED', lastAction: acceptance }

const pass = {
  passId: 12,
  phase: 'ENDED',
  result: 'MISMATCH',
  startedAt: '2026-12-22T03:00:00.000Z',
  movedAt: '2026-12-22T03:02:00.000Z',
  endedAt: '2026-12-22T03:02:00.000Z',
  startedBy: 'TIMER',
  askedByChange: null,
  stopAskedByChange: null,
  stopped: false,
  walked: true,
  entriesFrom: '100',
  entriesUntil: '900',
  entriesNotAsked: 0,
  ledgerWentBack: false,
  asksFailed: 0,
  leasedBy: null,
  leasedUntil: null,
  entriesWalked: 900,
  entriesOfRemittances: 410,
  remittancesRead: 401,
  matched: 390,
  inProgress: 5,
  differing: 1,
  notCompared: 0,
  findings: 1,
  lapReadSince: null,
  lap: null,
}

const lap = {
  lapId: 3,
  startedAt: '2026-12-21T22:00:00.000Z',
  movedAt: '2026-12-22T03:01:00.000Z',
  endedAt: null,
  afterTheLedgerWentBack: false,
  reads: 'REMITTANCES',
  remittancesRead: 52000,
  entriesRead: 0,
  heldBy: null,
  givenUpBy: null,
}

const reading = { ...pass, result: 'PASS', findings: 0, differing: 0, lapReadSince: '2026-12-22T03:00:30.000Z', lap }

const waiting = { remittances: 37, oldestListedAt: '2026-12-21T23:30:00.000Z' }

const running = { ...pass, passId: 13, phase: 'COMPARING', result: null, endedAt: null, findings: null }

const findings = (...listed: object[]) => ({ body: { findings: listed, nextBefore: null as number | null } })
const passes = (...listed: object[]) => ({ body: { passes: listed, nextBefore: null as number | null, listed: waiting } })
const refusal = (status: number, error: string, message = 'Said by the server.') => ({ status, body: { error, message } })

function routesOf(role: TestRole = 'OPERATOR') {
  return {
    ...signedInAs(role),
    [passesRoute]: passes(pass),
    [openRoute]: findings(finding),
    [acceptedRoute]: findings(),
    [notComparedRoute]: findings(),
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

async function accepts(user: ReturnType<typeof renderApp>) {
  await user.type(await screen.findByLabelText('Reason for finding 7'), ' Settled by hand ')
  await user.type(screen.getByLabelText('Evidence for finding 7'), 'INC-7')
  await user.click(screen.getByRole('button', { name: 'Accept' }))
}

describe('the check of the remittances against the ledger', () => {
  test('shows the passes, what differs and what was not compared, and a viewer has no action', async () => {
    fakeRoutes({
      ...routesOf('VIEWER'),
      [passesRoute]: passes(
        { ...running, asksFailed: 8 },
        { ...pass, result: 'INCOMPLETE', walked: false, entriesNotAsked: 2, ledgerWentBack: true, notCompared: 4 },
        { ...pass, passId: 11, result: 'PASS', findings: 0, differing: 0 },
      ),
      [acceptedRoute]: findings({ ...accepted, findingId: 5, namedId: 'r-5' }),
      [notComparedRoute]: findings({ ...finding, findingId: 6, namedId: 'r-6', kind: 'NOT_COMPARED', state: 'NOT_COMPARED' }),
    })
    renderApp('/remittance-ledger-check')

    const row = within(await (await open()).findByRole('row', { name: /r-7/ }))
    expect(row.getByText('The ledger lacks a record')).toBeInTheDocument()
    expect(row.getByText('COMPLETED, member 1 to member 2, amount 600')).toBeInTheDocument()
    expect(row.getByText('NOTHING')).toBeInTheDocument()

    const recent = await region('Recent passes')
    const incomplete = within(await recent.findByRole('row', { name: /^12 / }))
    expect(incomplete.getByText('Did not look at everything')).toBeInTheDocument()
    expect(incomplete.getByText('The walk of the journal did not reach its end')).toBeInTheDocument()
    expect(incomplete.getByText('4 remittances could not be compared')).toBeInTheDocument()
    expect(incomplete.getByText('The ledger answered from an earlier state than before')).toBeInTheDocument()
    expect(incomplete.getByText('The ledger did not answer about 2 entries without a remittance')).toBeInTheDocument()
    const goesOn = within(recent.getByRole('row', { name: /^13 / }))
    expect(goesOn.getByText('Running: compares the remittances')).toBeInTheDocument()
    expect(goesOn.getByText('Not yet')).toBeInTheDocument()
    expect(goesOn.getByText('The ledger did not answer the last 8 requests')).toBeInTheDocument()
    expect(within(recent.getByRole('row', { name: /^11 / })).getByText('No difference')).toBeInTheDocument()

    const taken = within(await (await acceptedOnes()).findByRole('row', { name: /r-5/ }))
    expect(taken.getByText(/operator-kim/)).toHaveTextContent('System fault: Settled by hand, evidence INC-7')
    expect(await (await region('Remittances not compared')).findByRole('row', { name: /r-6/ })).toBeInTheDocument()

    expect(recent.getByRole('columnheader', { name: 'Lap read' })).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Accept' })).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Withdraw' })).not.toBeInTheDocument()
    expect(screen.queryByLabelText(/^Reason for/)).not.toBeInTheDocument()
    expect(screen.getAllByRole('button', { name: 'Show history' })).toHaveLength(2)
    expect(screen.getByRole('link', { name: 'Remittance ledger check' })).toHaveAttribute('aria-current', 'page')
  })

  test('tells a pass a pause stopped from one the ledger left incomplete, and says who started a pass', async () => {
    const stoppedByAPause = /A pause of the check stopped the pass before its end\. Scheduled jobs says who paused it and why/
    const byStaff = 'Asked for by a staff member, change 7'
    fakeRoutes({
      ...routesOf(),
      [passesRoute]: passes(
        { ...pass, passId: 14, result: 'PASS', findings: 0, startedBy: 'STAFF', askedByChange: 7 },
        { ...pass, passId: 13, result: 'INCOMPLETE', stopAskedByChange: 5, stopped: true },
        { ...pass, result: 'INCOMPLETE', walked: false },
        { ...pass, passId: 11, result: 'MISMATCH', stopAskedByChange: 5 },
      ),
    })
    renderApp('/remittance-ledger-check')

    const recent = await region('Recent passes')
    const stopped = within(await recent.findByRole('row', { name: /^13 / }))
    expect(stopped.getByText(stoppedByAPause)).toBeInTheDocument()
    expect(stopped.queryByText(byStaff)).not.toBeInTheDocument()
    const leftByTheLedger = within(recent.getByRole('row', { name: /^12 / }))
    expect(leftByTheLedger.getByText('The walk of the journal did not reach its end')).toBeInTheDocument()
    expect(leftByTheLedger.queryByText(stoppedByAPause)).not.toBeInTheDocument()
    expect(within(recent.getByRole('row', { name: /^11 / })).queryByText(stoppedByAPause)).not.toBeInTheDocument()
    expect(within(recent.getByRole('row', { name: /^14 / })).getByText(byStaff)).toBeInTheDocument()
    expect(recent.getByRole('link', { name: 'Scheduled jobs' })).toHaveAttribute('href', '/scheduled-jobs')
  })

  test.each([
    ['no pass read one', passes(running, pass), ['No pass on this page read an old remittance.']],
    [
      'it reads the remittances',
      passes({ ...reading, passId: 13, result: null, endedAt: null, findings: null, phase: 'LOOKING_AGAIN' }, pass),
      ['Lap 3, begun Dec 21, 2026, 10:00 PM UTC, reads the old remittances: 52000 read.', 'Pass 13 read it last. It last moved Dec 22, 2026, 3:01 AM UTC.'],
    ],
    [
      'it waits for the ledger',
      passes({ ...reading, lap: { ...lap, heldBy: 'POST /ledger/remittance-entries-by-id: 503' } }),
      ['Lap 3, begun Dec 21, 2026, 10:00 PM UTC, reads the old remittances: 52000 read.', 'It stands still: POST /ledger/remittance-entries-by-id: 503'],
    ],
    [
      'it reads the journal',
      passes({ ...reading, lap: { ...lap, reads: 'ENTRIES', remittancesRead: 990000, entriesRead: 41000 } }),
      ['Lap 3, begun Dec 21, 2026, 10:00 PM UTC, read 990000 old remittances and reads the journal: 41000 entries read.'],
    ],
    [
      'it waits for a money-service that does not know the old entries',
      passes({ ...reading, lap: { ...lap, reads: 'ENTRIES', remittancesRead: 990000, heldBy: 'money-service answered /ledger/remittance-entries with the status 404' } }),
      [
        'Lap 3, begun Dec 21, 2026, 10:00 PM UTC, read 990000 old remittances and reads the journal: 0 entries read.',
        'It stands still: money-service answered /ledger/remittance-entries with the status 404',
      ],
    ],
    [
      'it ended',
      passes(pass, { ...reading, passId: 11, lap: { ...lap, reads: 'ENTRIES', remittancesRead: 990000, entriesRead: 4100000, endedAt: '2026-12-22T02:30:00.000Z' } }),
      [
        'Lap 3 read every old remittance and every entry of the journal from Dec 21, 2026, 10:00 PM UTC to Dec 22, 2026, 2:30 AM UTC: 990000 remittances and 4100000 entries.',
        'Pass 11 read it last.',
      ],
    ],
    [
      'it was given up and the next began after the ledger went back',
      passes({ ...reading, lap: { ...lap, lapId: 4, afterTheLedgerWentBack: true, remittancesRead: 10 } }, { ...reading, passId: 11, lap: { ...lap, givenUpBy: 'the ledger went back or is another ledger' } }),
      ['Lap 4, begun Dec 21, 2026, 10:00 PM UTC, reads the old remittances: 10 read.', 'It began because the ledger went back, so each pass reads it until the pass is 55 minutes old.'],
    ],
    ['the newest was given up', passes({ ...reading, lap: { ...lap, endedAt: '2026-12-22T02:30:00.000Z', givenUpBy: 'the ledger went back or is another ledger' } }), ['Lap 3 was given up Dec 22, 2026, 2:30 AM UTC after 52000 remittances and 0 entries: the ledger went back or is another ledger']],
  ])('says where the lap over the old remittances is when %s', async (_, listed, said) => {
    fakeRoutes({ ...routesOf(), [passesRoute]: listed })
    renderApp('/remittance-ledger-check')

    const old = await region('Old remittances read again')
    for (const line of said) expect(await old.findByText(line)).toBeInTheDocument()
  })

  test('the page says that a lap reads the old remittances and then the journal', async () => {
    fakeRoutes(routesOf())
    renderApp('/remittance-ledger-check')

    const old = await region('Old remittances read again')
    expect(old.getByText(/and then the whole journal a part at a time/)).toBeInTheDocument()
    expect(old.getByText(/An old entry that names no remittance is found when the lap comes to it/)).toBeInTheDocument()
    expect(old.queryByText(/does not read the old entries/)).not.toBeInTheDocument()
  })

  test('a pass tells the lap it read and a running one that it reads the old remittances', async () => {
    fakeRoutes({ ...routesOf(), [passesRoute]: passes({ ...reading, passId: 13, result: null, endedAt: null, findings: null, phase: 'LOOKING_AGAIN' }, pass) })
    renderApp('/remittance-ledger-check')

    const recent = await region('Recent passes')
    const goesOn = within(await recent.findByRole('row', { name: /^13 / }))
    expect(goesOn.getByText('Running: reads the old remittances again')).toBeInTheDocument()
    expect(goesOn.getByRole('cell', { name: '3' })).toBeInTheDocument()
    expect(within(recent.getByRole('row', { name: /^12 / })).getByRole('cell', { name: '-' })).toBeInTheDocument()
  })

  test.each([
    ['no pass ran', passes(), /No pass has run yet, so nothing is known about the ledger/],
    ['the first pass still runs', passes(running), /No pass has ended yet, so nothing is known about the ledger/],
    ['a pass found nothing', passes(running, { ...pass, result: 'PASS', findings: 0 }), /Pass 12, which ended .*, looked at what was new or listed and found no difference/],
    ['a pass did not look at everything', passes({ ...pass, result: 'INCOMPLETE', walked: false }), /Pass 12, the newest that ended, did not look at everything/],
    ['every difference was accepted or mended', passes(pass), /Pass 12, the newest that ended, found differences\. Each was accepted or mended since/],
    ['the passes cannot be read', { status: 503 }, /The passes could not be read, so it is not known whether one looked/],
  ])('an empty list says what it means when %s', async (_, listed, said) => {
    fakeRoutes({ ...routesOf(), [openRoute]: findings(), [passesRoute]: listed })
    renderApp('/remittance-ledger-check')

    expect(await (await open()).findByText(said)).toBeInTheDocument()
  })

  test.each([
    ['some wait', waiting, '37 remittances wait to be compared, the oldest listed Dec 21, 2026, 11:30 PM UTC.'],
    ['one waits', { remittances: 1, oldestListedAt: '2026-12-21T23:30:00.000Z' }, '1 remittance waits to be compared, listed Dec 21, 2026, 11:30 PM UTC.'],
    ['none waits', { remittances: 0, oldestListedAt: null }, 'No remittance waits to be compared.'],
  ])('says how many remittances wait on the list and since when: %s', async (_, listed, said) => {
    fakeRoutes({ ...routesOf(), [passesRoute]: { body: { passes: [pass], nextBefore: null, listed } } })
    renderApp('/remittance-ledger-check')

    expect(await (await region('Remittances that wait to be compared')).findByText(said)).toBeInTheDocument()
  })

  test('names each kind of finding, and offers no action on a remittance that was not compared', async () => {
    const of = (findingId: number, kind: string) => ({ ...finding, findingId, namedId: `r-${String(findingId)}`, kind })
    fakeRoutes({
      ...routesOf(),
      [openRoute]: findings(of(1, 'MISSING'), of(2, 'UNEXPECTED'), of(3, 'MISMATCH'), of(4, 'ENTRY_WITHOUT_A_REMITTANCE')),
      [notComparedRoute]: findings({ ...of(6, 'NOT_COMPARED'), state: 'NOT_COMPARED' }),
    })
    renderApp('/remittance-ledger-check')

    const listed = await open()
    expect(within(await listed.findByRole('row', { name: /r-1/ })).getByText('The ledger lacks a record')).toBeInTheDocument()
    expect(within(listed.getByRole('row', { name: /r-2/ })).getByText('The ledger holds more than the remittance allows')).toBeInTheDocument()
    expect(within(listed.getByRole('row', { name: /r-3/ })).getByText('The two sides differ')).toBeInTheDocument()
    expect(within(listed.getByRole('row', { name: /r-4/ })).getByText('An entry without a remittance')).toBeInTheDocument()
    const left = within(await (await region('Remittances not compared')).findByRole('row', { name: /r-6/ }))
    expect(left.getByText('Not compared')).toBeInTheDocument()
    expect(left.queryByRole('button', { name: 'Accept' })).not.toBeInTheDocument()
    expect(screen.getAllByRole('button', { name: 'Accept' })).toHaveLength(4)
  })

  test('marks a finding the newest pass that ended did not see, and not one a running pass has yet to reach', async () => {
    fakeRoutes({
      ...routesOf(),
      [passesRoute]: passes(running, pass),
      [openRoute]: findings(finding, { ...finding, findingId: 3, namedId: 'r-3', firstPassId: 2, lastPassId: 9 }),
    })
    renderApp('/remittance-ledger-check')

    const stale = within(await (await open()).findByRole('row', { name: /r-3/ }))
    expect(await stale.findByText('Pass 12, the newest that ended, did not see it')).toBeInTheDocument()
    expect(within(screen.getByRole('row', { name: /r-7/ })).queryByText(/did not see it/)).not.toBeInTheDocument()
  })

  test('shows what was accepted beside what a finding shows now', async () => {
    fakeRoutes({ ...routesOf(), [openRoute]: findings({ ...finding, ledger: 'AGREES, SUCCEEDED', lastAction: acceptance }) })
    renderApp('/remittance-ledger-check')

    const row = within(await (await open()).findByRole('row', { name: /r-7/ }))
    expect(row.getByText('Changed after it was accepted')).toBeInTheDocument()
    expect(row.getAllByText('Now')).toHaveLength(2)
    expect(row.getAllByText('Accepted')).toHaveLength(2)
    expect(row.getByText('AGREES, SUCCEEDED')).toBeInTheDocument()
    expect(row.getByText('NOTHING')).toBeInTheDocument()
    expect(row.getByText(/operator-kim/)).toBeInTheDocument()
  })

  test('an operator accepts exactly what the page showed, only with a reason and evidence', async () => {
    const { received, change } = changingRoutes({ ...routesOf(), [acceptRoute]: { body: accepted } })
    const user = renderApp('/remittance-ledger-check')

    await user.type(await screen.findByLabelText('Reason for finding 7'), 'Settled by hand')
    expect(screen.getByRole('button', { name: 'Accept' })).toBeDisabled()
    await user.clear(screen.getByLabelText('Reason for finding 7'))
    change({ [openRoute]: findings(), [acceptedRoute]: findings(accepted) })
    await accepts(user)

    expect(await screen.findByRole('status')).toHaveTextContent('Finding 7 of r-7 is accepted as it was shown.')
    expect(sentTo(received, acceptRoute).map(jsonBody)).toEqual([
      {
        reasonCode: 'CONFIRMED_WITH_THE_OTHER_SIDE',
        reason: 'Settled by hand',
        reference: 'INC-7',
        remittanceService: 'COMPLETED, member 1 to member 2, amount 600',
        ledger: 'NOTHING',
      },
    ])
    expect(await (await acceptedOnes()).findByRole('row', { name: /r-7/ })).toBeInTheDocument()
    await waitFor(() => {
      expect(screen.queryByRole('button', { name: 'Accept' })).not.toBeInTheDocument()
    })
  })

  test('a finding that changed is read again and accepted only by a new reason and a new press', async () => {
    const { received, change } = changingRoutes({ ...routesOf(), [acceptRoute]: refusal(409, 'FINDING_CHANGED') })
    const user = renderApp('/remittance-ledger-check')
    await screen.findByLabelText('Reason for finding 7')
    const now = { ...finding, ledger: 'DISAGREES, no entries' }
    change({ [openRoute]: findings(now) })
    await accepts(user)

    const row = within(await (await open()).findByRole('row', { name: /DISAGREES, no entries/ }))
    expect(await row.findByRole('alert')).toHaveTextContent('This finding shows something else than what you accepted, so nothing was kept.')
    expect(row.getByText('What this finding shows changed while the page was open. Read both sides again before you give a reason.')).toBeInTheDocument()
    expect(screen.getByLabelText('Reason for finding 7')).toHaveValue('')
    expect(screen.getByRole('button', { name: 'Accept' })).toBeDisabled()
    expect(sentTo(received, acceptRoute)).toHaveLength(1)

    change({ [acceptRoute]: { body: { ...now, state: 'ACCEPTED', lastAction: { ...acceptance, ledger: now.ledger } } } })
    await accepts(user)
    expect(await screen.findByRole('status')).toHaveTextContent('Finding 7 of r-7 is accepted')
    expect(sentTo(received, acceptRoute).map(jsonBody)).toEqual([
      expect.objectContaining({ ledger: 'NOTHING' }),
      expect.objectContaining({ ledger: 'DISAGREES, no entries' }),
    ])
  })

  test.each([
    ['cleared', refusal(409, 'FINDING_CLEARED'), 'A later pass no longer found this difference'],
    ['not acceptable', refusal(409, 'FINDING_NOT_ACCEPTABLE', 'No pass that walked the whole journal has shown it.'), 'cannot be accepted yet, so nothing was kept. No pass that walked the whole journal has shown it.'],
    ['cut evidence', refusal(409, 'FINDING_EVIDENCE_CUT'), 'too long to be kept whole'],
    ['a bad request', refusal(400, 'EVIDENCE_REQUIRED', 'Send in reference where the evidence is kept.'), 'Nothing was kept. Send in reference where the evidence is kept.'],
    ['a role that may not', { status: 403 }, 'Your account may not do this, so nothing was kept.'],
    ['no name', refusal(403, 'STAFF_NOT_NAMED'), 'Your account may not do this, so nothing was kept.'],
    ['a service that is down', { status: 503, body: { status: 503, path: '/remittance' } }, 'it is not known whether this was kept'],
    ['a lost answer', 'unreachable' as const, 'it is not known whether this was kept'],
    ['an answer the gateway lost', { status: 504, text: 'upstream timeout' }, 'it is not known whether this was kept'],
  ])('says what a refusal means and sends nothing again: %s', async (_, reply, said) => {
    const received = fakeRoutes({ ...routesOf(), [acceptRoute]: reply })
    const user = renderApp('/remittance-ledger-check')
    await accepts(user)

    expect(await screen.findByRole('alert')).toHaveTextContent(said)
    await waitFor(() => {
      expect(sentTo(received, openRoute).length).toBeGreaterThan(1)
    })
    expect(sentTo(received, acceptRoute)).toHaveLength(1)
    expect(screen.getByLabelText('Reason for finding 7')).toHaveValue(' Settled by hand ')
  })

  test('a refusal stays on the page when the finding moved to the accepted ones or left the lists', async () => {
    const { change } = changingRoutes({ ...routesOf(), [acceptRoute]: refusal(409, 'FINDING_ALREADY_ACCEPTED') })
    const user = renderApp('/remittance-ledger-check')
    await screen.findByLabelText('Reason for finding 7')
    change({ [openRoute]: findings(), [acceptedRoute]: findings(accepted) })
    await accepts(user)

    const row = within(await (await acceptedOnes()).findByRole('row', { name: /r-7/ }))
    expect(row.getByRole('alert')).toHaveTextContent('This finding is already accepted as it is now')

    change({ [acceptedRoute]: findings(), [withdrawRoute]: refusal(409, 'FINDING_CLEARED') })
    await user.type(screen.getByLabelText('Reason for the acceptance of finding 7'), 'By mistake')
    await user.click(screen.getByRole('button', { name: 'Withdraw' }))
    await waitFor(() => {
      expect(screen.queryByRole('row', { name: /r-7/ })).not.toBeInTheDocument()
    })
    expect(screen.getByRole('alert')).toHaveTextContent('Finding 7 of r-7: A later pass no longer found this difference')
  })

  test('an operator withdraws an acceptance with a reason, and a repeat says that nothing was left to withdraw', async () => {
    const { received, change } = changingRoutes({
      ...routesOf(),
      [openRoute]: findings(),
      [acceptedRoute]: findings(accepted),
      [withdrawRoute]: refusal(409, 'FINDING_NOT_ACCEPTED'),
    })
    const user = renderApp('/remittance-ledger-check')

    const withdraw = await screen.findByRole('button', { name: 'Withdraw' })
    expect(withdraw).toBeDisabled()
    await user.type(screen.getByLabelText('Reason for the acceptance of finding 7'), 'By mistake')
    await user.click(withdraw)
    expect(await screen.findByRole('alert')).toHaveTextContent('This acceptance was already withdrawn')

    change({ [withdrawRoute]: { body: { ...finding, lastAction: { ...acceptance, action: 'WITHDRAW' } } } })
    await user.click(screen.getByRole('button', { name: 'Withdraw' }))
    expect(await screen.findByRole('status')).toHaveTextContent('The acceptance of finding 7 of r-7 is withdrawn, and the alert counts it again.')
    expect(screen.queryByRole('alert')).not.toBeInTheDocument()
    expect(sentTo(received, withdrawRoute).map(jsonBody)).toEqual(
      Array.from({ length: 2 }, () => ({ reasonCode: 'CONFIRMED_WITH_THE_OTHER_SIDE', reason: 'By mistake' })),
    )
  })

  test('sends one request while the answer is awaited', async () => {
    const held = heldReply()
    const received = fakeRoutes({ ...routesOf(), [acceptRoute]: held.reply })
    const user = renderApp('/remittance-ledger-check')
    await accepts(user)

    expect(screen.getByRole('button', { name: 'Accept' })).toBeDisabled()
    await user.click(screen.getByRole('button', { name: 'Accept' }))
    held.release({ body: accepted })
    expect(await screen.findByRole('status')).toBeInTheDocument()
    expect(sentTo(received, acceptRoute)).toHaveLength(1)
  })

  test('shows every action on a finding with what was accepted, a page at a time', async () => {
    fakeRoutes({
      ...routesOf('VIEWER'),
      [actionsRoute]: {
        body: {
          actions: [{ ...acceptance, actionId: 5, action: 'WITHDRAW', reason: 'By mistake', reference: null, remittanceService: null, ledger: null }],
          nextBefore: 5,
        },
      },
      [`${actionsRoute}?before=5`]: { body: { actions: [{ ...acceptance, staff: null }], nextBefore: null } },
    })
    const user = renderApp('/remittance-ledger-check')
    await user.click(await screen.findByRole('button', { name: 'Show history' }))

    expect(await screen.findByText(/Withdrawn by operator-kim: .*By mistake/)).toBeInTheDocument()
    await user.click(within(screen.getByRole('navigation', { name: 'Pages of the actions on finding 7' })).getByRole('button', { name: 'Older' }))
    const first = await screen.findByText(/Accepted by a staff member who is not named: .*Settled by hand, evidence INC-7/)
    expect(first).toHaveTextContent('remittance-service: COMPLETED, member 1 to member 2, amount 600')
    expect(first).toHaveTextContent('Ledger: NOTHING')
  })

  test('pages each list by its own mark, and judges the findings by the newest passes', async () => {
    const older = { ...finding, findingId: 2, namedId: 'r-2' }
    fakeRoutes({
      ...routesOf(),
      [openRoute]: { body: { findings: [finding], nextBefore: 7 } },
      [`${openRoute}&before=7`]: findings(older),
      [passesRoute]: { body: { passes: [pass], nextBefore: 12, listed: waiting } },
      [`${passesRoute}?before=12`]: passes({ ...pass, passId: 11 }),
    })
    const user = renderApp('/remittance-ledger-check')

    await user.click(within(await screen.findByRole('navigation', { name: 'Pages of the passes' })).getByRole('button', { name: 'Older' }))
    expect(await (await region('Recent passes')).findByRole('row', { name: /^11 / })).toBeInTheDocument()
    await user.click(within(screen.getByRole('navigation', { name: 'Pages of the differences' })).getByRole('button', { name: 'Older' }))
    expect(await (await open()).findByRole('row', { name: /r-2/ })).toBeInTheDocument()
    expect(screen.queryByText(/did not see it/)).not.toBeInTheDocument()
    expect((await region('Recent passes')).getByRole('row', { name: /^11 / })).toBeInTheDocument()
  })
})
