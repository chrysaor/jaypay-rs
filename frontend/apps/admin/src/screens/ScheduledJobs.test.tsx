import { fakeRoutes, fakeServer, heldReply, jsonBody, type ReceivedRequest, type Reply } from '@jaypay/api/testing'
import { screen, waitFor, within } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, test, vi } from 'vitest'
import { region, renderApp, signedInAs, type TestRole } from '../test/render'

const page = '/scheduled-jobs'
const topUps = 'check-top-ups-against-the-ledger'
const payments = 'check-payments-against-the-ledger'
const walletJobs = 'GET /api/wallet/wallet/jobs'
const paymentJobs = 'GET /api/payment/payment/jobs'
const walletChanges = `${walletJobs}/${topUps}/changes`
const paymentChanges = `${paymentJobs}/${payments}/changes`
const remittances = 'check-remittances-against-the-ledger'
const remittanceJobs = 'GET /api/remittance/remittance/jobs'
const remittanceChanges = `${remittanceJobs}/${remittances}/changes`
const runOfTheRemittances = `POST /api/remittance/remittance/jobs/${remittances}/run-now`
const forgets = 'forget-handled-recharges'
const moneyQueryJobs = 'GET /api/money-query/money/query/jobs'
const moneyQueryChanges = `${moneyQueryJobs}/${forgets}/changes`
const pauseOfTheDeletion = `POST /api/money-query/money/query/jobs/${forgets}/pause`
const resumeOfTheDeletion = `POST /api/money-query/money/query/jobs/${forgets}/resume`
const notices = 'tell-of-confirmed-bank-accounts'
const bankingJobs = 'GET /api/banking/banking/jobs'
const bankingChanges = `${bankingJobs}/${notices}/changes`
const runOfTheNotices = `POST /api/banking/banking/jobs/${notices}/run-now`
const batches = 'post-the-payments-of-batches'
const moneyJobs = 'GET /api/money/money/jobs'
const moneyChanges = `${moneyJobs}/${batches}/changes`
const runOfTheBatches = `POST /api/money/money/jobs/${batches}/run-now`
const pauseRoute = `POST /api/wallet/wallet/jobs/${topUps}/pause`
const resumeRoute = `POST /api/wallet/wallet/jobs/${topUps}/resume`
const runRoute = `POST /api/wallet/wallet/jobs/${topUps}/run-now`
const runOfThePayments = `POST /api/payment/payment/jobs/${payments}/run-now`

const idle = {
  name: topUps,
  periodSeconds: 3600,
  offsetSeconds: 0,
  states: ['IDLE'],
  readAt: '2026-12-26T03:20:00.000Z',
  nextSlotAt: '2026-12-26T04:00:00.000Z',
  paused: null,
  runAsked: null,
  openRun: null,
}

const ofThePayments = { ...idle, name: payments, offsetSeconds: 1800, nextSlotAt: '2026-12-26T03:30:00.000Z' }
const ofTheRemittances = { ...idle, name: remittances, offsetSeconds: 900, nextSlotAt: '2026-12-26T04:15:00.000Z' }

const ofTheDeletion = { ...idle, name: forgets, offsetSeconds: 300, nextSlotAt: '2026-12-26T04:05:00.000Z' }

const ofTheNotices = { ...idle, name: notices, periodSeconds: 600, nextSlotAt: '2026-12-26T03:30:00.000Z' }

const ofTheBatches = { ...idle, name: batches, periodSeconds: 60, nextSlotAt: '2026-12-26T03:21:00.000Z' }

const pause = {
  changeId: 5,
  action: 'PAUSE',
  requestKey: 'key-of-the-pause',
  staff: 'admin-lee',
  reasonCode: 'SYSTEM_FAULT',
  reason: 'The ledger is restored',
  reference: 'INC-9',
  pausedUntil: '2026-12-26T09:00:00.000Z',
  withdrewChange: null,
  changedAt: '2026-12-26T03:10:00.000Z',
}

const resume = { ...pause, changeId: 6, action: 'RESUME', staff: 'operator-kim', reason: 'The restore ended', reference: null, pausedUntil: null }

const asked = { ...pause, changeId: 7, action: 'RUN_NOW', staff: 'operator-kim', reason: 'Compare after the restore', reference: null, pausedUntil: null }

const run = {
  runId: 12,
  startedAt: '2026-12-26T03:00:00.000Z',
  startedBy: 'TIMER',
  movedAt: '2026-12-26T03:19:00.000Z',
  stopAskedByChange: null,
  leasedBy: 'wallet-1',
  leasedUntil: '2026-12-26T03:24:00.000Z',
}

const paused = { ...idle, states: ['PAUSED'], paused: pause }

const jobs = (...listed: object[]) => ({ body: { jobs: listed } })
const changes = (...listed: object[]) => ({ body: { changes: listed, nextBefore: null as number | null } })
const refusal = (status: number, error: string, message = 'Said by the server.') => ({ status, body: { error, message } })

type Routes = Partial<Record<string, Reply | Promise<Reply>>>

function routesOf(role: TestRole = 'ADMIN', job: object = idle): Routes {
  return {
    ...signedInAs(role),
    [walletJobs]: jobs(job),
    [paymentJobs]: jobs(ofThePayments),
    [remittanceJobs]: jobs(ofTheRemittances),
    [walletChanges]: changes(),
    [remittanceChanges]: changes(),
    [paymentChanges]: changes(),
    [moneyQueryJobs]: jobs(ofTheDeletion),
    [moneyQueryChanges]: changes(),
    [bankingJobs]: jobs(ofTheNotices),
    [bankingChanges]: changes(),
    [moneyJobs]: jobs(ofTheBatches),
    [moneyChanges]: changes(),
  }
}

function changingRoutes(first: Routes) {
  const routes = { ...first }
  const received = fakeServer((request) => routes[`${request.method} ${request.url.split('?')[0] ?? ''}`] ?? { status: 404 })
  return { received, change: (next: Routes) => Object.assign(routes, next) }
}

function sentTo(received: ReceivedRequest[], route: string) {
  return received.filter((request) => `${request.method} ${request.url}` === route)
}

const checkOfTheTopUps = () => region('Check of the top-ups against the ledger')
const checkOfThePayments = () => region('Check of the payments against the ledger')

type User = ReturnType<typeof renderApp>

async function givesAReason(user: User, of: string, reason = ' The ledger is restored ') {
  await user.type(await screen.findByLabelText(`Reason for ${of}`), reason)
  await user.type(screen.getByLabelText(`Reference for ${of}`), 'INC-9')
}

async function pauses(user: User, until = '2026-12-26T09:00') {
  const job = await checkOfTheTopUps()
  await user.click(await job.findByRole('button', { name: 'Pause' }))
  await givesAReason(user, 'the pause of the check of the top-ups')
  await user.type(screen.getByLabelText('Pause the check of the top-ups until (UTC)'), until)
  await user.click(screen.getByRole('button', { name: 'Send the pause' }))
}

async function asksForARun(user: User) {
  const job = await checkOfTheTopUps()
  await user.click(await job.findByRole('button', { name: 'Run now' }))
  await givesAReason(user, 'the run of the check of the top-ups', 'Compare after the restore')
  await user.click(screen.getByRole('button', { name: 'Ask for the run' }))
}

async function resumes(user: User) {
  const job = await checkOfTheTopUps()
  await user.click(await job.findByRole('button', { name: 'Resume' }))
  await givesAReason(user, 'the resume of the check of the top-ups', 'The restore ended')
  await user.click(screen.getByRole('button', { name: 'Send the resume' }))
}

describe('the scheduled jobs', () => {
  test.each<[TestRole, string[], string[]]>([
    ['VIEWER', [], []],
    ['OPERATOR', ['Run now'], ['Resume']],
    ['ADMIN', ['Pause', 'Run now'], ['Resume', 'Change the end']],
  ])('shows a %s the buttons of that role only', async (role, ofAnIdleJob, ofAPausedJob) => {
    fakeRoutes({ ...routesOf(role), [paymentJobs]: jobs({ ...ofThePayments, states: ['PAUSED'], paused: pause }) })
    renderApp(page)

    const idleJob = await checkOfTheTopUps()
    const pausedJob = await checkOfThePayments()
    expect(await idleJob.findByText(/The next pass starts in the slot that begins Dec 26, 2026, 4:00 AM UTC/)).toBeInTheDocument()
    expect(idleJob.queryAllByRole('button').map((button) => button.textContent)).toEqual(ofAnIdleJob)
    expect(pausedJob.queryAllByRole('button').map((button) => button.textContent)).toEqual(ofAPausedJob)
    expect(screen.getByRole('link', { name: 'Scheduled jobs' })).toHaveAttribute('aria-current', 'page')
  })

  test('says of each job the service, the hour and where its passes are', async () => {
    fakeRoutes(routesOf('VIEWER'))
    renderApp(page)

    const first = await checkOfTheTopUps()
    expect(first.getByText('wallet-service, every hour at minute 0')).toBeInTheDocument()
    expect(first.getByText('Waits for its slot')).toBeInTheDocument()
    expect(first.getByRole('link', { name: 'Passes of this check' })).toHaveAttribute('href', '/top-up-ledger-check')
    expect(await first.findByText('No staff member paused, resumed or asked for a run yet.')).toBeInTheDocument()
    const second = await checkOfThePayments()
    expect(second.getByText('payment-service, every hour at minute 30')).toBeInTheDocument()
    expect(second.getByRole('link', { name: 'Passes of this check' })).toHaveAttribute('href', '/payment-ledger-check')
  })

  test('says of the deletion in money-query-service what a pause and a resume of it mean, and nothing about the ledger', async () => {
    const stalled = { ...ofTheDeletion, states: ['STALLED'], openRun: { ...run, leasedBy: null, leasedUntil: null } }
    const { change } = changingRoutes({
      ...routesOf('ADMIN'),
      [moneyQueryJobs]: jobs(stalled),
      [pauseOfTheDeletion]: { body: { change: pause, job: { ...ofTheDeletion, states: ['PAUSED'], paused: pause } } },
      [resumeOfTheDeletion]: { body: { change: resume, job: ofTheDeletion } },
    })
    const user = renderApp(page)

    const job = await region('Deletion of the old records of counted top-ups')
    expect(job.getByText('money-query-service, every hour at minute 5')).toBeInTheDocument()
    expect(job.queryByRole('link', { name: 'Passes of this check' })).not.toBeInTheDocument()
    expect(
      job.getByText(/Pass 12, started .* by the timer, has not moved since Dec 26, 2026, 3:19 AM UTC\. The next start of the job takes it up: read the log of the last pod of its CronJob, or of the service where no CronJob runs\.$/),
    ).toBeInTheDocument()
    await user.click(job.getByRole('button', { name: 'Pause' }))
    expect(within(job.getByText(/Before you pause the deletion of the old records of counted top-ups/)).getAllByRole('listitem').map((item) => item.textContent)).toEqual([
      'While the deletion is paused, the records that say which top-ups were counted stay past their 30 days, and the table grows. No total changes.',
      'No alert fires for a deletion that is paused. This page shows the pause until it ends.',
      'The pause holds no payout to a merchant, no top-up and no payment back. It stops this deletion and nothing else.',
      'A pass the pause stopped does not come back with the resume. The pass of the next hour deletes what it left.',
    ])
    await givesAReason(user, 'the pause of the deletion of the old records of counted top-ups')
    await user.type(screen.getByLabelText('Pause the deletion of the old records of counted top-ups until (UTC)'), '2026-12-26T09:00')
    change({ [moneyQueryJobs]: jobs({ ...ofTheDeletion, states: ['PAUSED'], paused: pause }) })
    await user.click(screen.getByRole('button', { name: 'Send the pause' }))
    expect(await job.findByRole('status')).toHaveTextContent(
      'The server kept the pause of the deletion of the old records of counted top-ups until Dec 26, 2026, 9:00 AM UTC as change 5. A pass that was open ends as not complete after the step it is in. What the job does now is shown above.',
    )
    await user.click(await job.findByRole('button', { name: 'Resume' }))
    await givesAReason(user, 'the resume of the deletion of the old records of counted top-ups', 'The restore ended')
    await user.click(screen.getByRole('button', { name: 'Send the resume' }))

    expect(await job.findByRole('status')).toHaveTextContent(
      'The server kept the resume of the deletion of the old records of counted top-ups as change 6. A pass the pause stopped does not come back, and its slot gets no second pass by the timer. Press Run now to delete now. What the job does now is shown above.',
    )
  })

  test('says of the notices of banking-service that they run every 10 minutes, what a pause of them means and when they are late', async () => {
    const late = { ...ofTheNotices, states: ['OVERDUE'], lastRun: null, overdueSlotAt: '2026-12-26T03:10:00.000Z' }
    const { received, change } = changingRoutes({
      ...routesOf('ADMIN'),
      [bankingJobs]: jobs(late),
      [runOfTheNotices]: { body: { change: asked, job: { ...ofTheNotices, states: ['RUN_ASKED'], runAsked: asked } } },
    })
    const user = renderApp(page)

    const job = await region('Notices of confirmed bank accounts')
    expect(job.getByText('banking-service, every 10 minutes')).toBeInTheDocument()
    expect(job.queryByRole('link', { name: 'Passes of this check' })).not.toBeInTheDocument()
    expect(
      job.getByText(
        'No pass started in the slot that began Dec 26, 2026, 3:10 AM UTC, and a pass starts within 5 minutes of its slot. Read the log of banking-service. Run now asks for a pass.',
      ),
    ).toBeInTheDocument()
    await user.click(job.getByRole('button', { name: 'Pause' }))
    expect(within(job.getByText(/Before you pause the notices of confirmed bank accounts/)).getAllByRole('listitem').map((item) => item.textContent)).toEqual([
      'A registration of a bank account still tells membership-service by itself. While the job is paused, a member whose notice was lost stays not valid and can use nothing until the job runs again.',
      'The job tells of the last 24 hours. After a longer pause it does not tell of the registrations before that, and a member whose notice was lost registers the account again.',
      'No alert fires for a job that is paused. This page shows the pause until it ends.',
      'The pause holds no registration, no payout to a merchant, no top-up and no payment back. It stops this job and nothing else.',
    ])
    await user.click(job.getByRole('button', { name: 'Cancel' }))
    await user.click(job.getByRole('button', { name: 'Run now' }))
    await givesAReason(user, 'the run of the notices of confirmed bank accounts', 'A member waits')
    change({ [bankingJobs]: jobs(ofTheNotices) })
    await user.click(screen.getByRole('button', { name: 'Ask for the run' }))

    expect(await job.findByRole('status')).toHaveTextContent('The next look of banking-service starts it, a minute later at most')
    expect(sentTo(received, runOfTheNotices)).toHaveLength(1)
  })

  test('says of the payments of the payout batches that a pause keeps the next payout of a merchant waiting, and asks for a run', async () => {
    const { received, change } = changingRoutes({
      ...routesOf('ADMIN'),
      [runOfTheBatches]: { body: { change: asked, job: { ...ofTheBatches, states: ['RUN_ASKED'], runAsked: asked } } },
    })
    const user = renderApp(page)

    const job = await region('Payments of the payout batches')
    expect(job.getByText('money-service, every 1 minute')).toBeInTheDocument()
    expect(job.queryByRole('link', { name: 'Passes of this check' })).not.toBeInTheDocument()
    await user.click(job.getByRole('button', { name: 'Pause' }))
    expect(within(job.getByText(/Before you pause the payments of the payout batches/)).getAllByRole('listitem').map((item) => item.textContent)).toEqual([
      'The money the bank moved is booked all the same. While the job is paused, no payment of a batch is confirmed, taken back or released for the next one.',
      'A merchant whose batch waits gets no next payout until the job ran again and its batch is done. Each other merchant is paid as before.',
      'No alert fires for a job that is paused. This page shows the pause until it ends.',
      'A run the pause stopped does not come back with the resume. The next run goes on after the last payment that was written.',
    ])
    await user.click(job.getByRole('button', { name: 'Cancel' }))
    await user.click(job.getByRole('button', { name: 'Run now' }))
    await givesAReason(user, 'the run of the payments of the payout batches', 'A merchant waits')
    change({ [moneyJobs]: jobs(ofTheBatches) })
    await user.click(screen.getByRole('button', { name: 'Ask for the run' }))

    expect(await job.findByRole('status')).toHaveTextContent('The next look of a worker starts it, a few seconds later')
    expect(sentTo(received, runOfTheBatches)).toHaveLength(1)
  })

  test.each([true, false])('says of the payouts by batch what a pause of them means, with their switch on: %s', async (switchedOn) => {
    const name = 'pay-merchants-by-batch'
    fakeRoutes({
      ...routesOf('ADMIN'),
      [paymentJobs]: jobs(ofThePayments, { ...idle, name, switchedOn, periodSeconds: 300 }),
      [`${paymentJobs}/${name}/changes`]: changes(),
    })
    const user = renderApp(page)
    const card = await region('Payouts of the merchants by batch')
    expect(card.getByText('payment-service, every 5 minutes')).toBeInTheDocument()
    expect(card.queryByText('Switched off') !== null).toBe(!switchedOn)
    expect(card.queryByText(/they pay no merchant/) !== null).toBe(!switchedOn)
    expect(card.getByRole('link', { name: 'Payout batches' })).toHaveAttribute('href', '/payout-batches')
    expect(card.getByRole('button', { name: 'Run now' })).toBeInTheDocument()
    await user.click(card.getByRole('button', { name: 'Pause' }))
    expect(card.getByText(/no merchant is paid/)).toBeInTheDocument()
    expect((await checkOfThePayments()).queryByText('Switched off')).not.toBeInTheDocument()
  })

  test('says in seconds how late a run of the payments of the payout batches may start', async () => {
    const late = { ...ofTheBatches, states: ['OVERDUE'], lastRun: null, overdueSlotAt: '2026-12-26T03:19:00.000Z' }
    changingRoutes({ ...routesOf(), [moneyJobs]: jobs(late) })
    renderApp(page)

    const job = await region('Payments of the payout batches')
    expect(job.getByText(/a pass starts within 30 seconds of its slot\. Read the log of money-service-jobs\./)).toBeInTheDocument()
  })

  test('says of a run asked for the deletion that the next wake of its CronJob starts it, up to an hour later, and not within a minute', async () => {
    const runOfTheDeletion = `POST /api/money-query/money/query/jobs/${forgets}/run-now`
    const askedFor = {
      ...ofTheDeletion,
      states: ['RUN_ASKED'],
      runAsked: asked,
    }
    const { change } = changingRoutes({
      ...routesOf('OPERATOR'),
      [runOfTheDeletion]: { body: { change: asked, job: askedFor } },
    })
    const user = renderApp(page)

    const job = await region('Deletion of the old records of counted top-ups')
    await user.click(await job.findByRole('button', { name: 'Run now' }))
    expect(
      job.getByText(
        'In a cluster the CronJob of this job starts the run at its next wake, minute 5 of the next hour at the latest, so up to an hour from now. Where the service starts the job itself, as in Compose, it begins within a minute.',
      ),
    ).toBeInTheDocument()
    await givesAReason(user, 'the run of the deletion of the old records of counted top-ups', 'Compare after the restore')
    change({ [moneyQueryJobs]: jobs(askedFor) })
    await user.click(screen.getByRole('button', { name: 'Ask for the run' }))

    expect(await job.findByRole('status')).toHaveTextContent(
      'The server kept the request for a run of the deletion of the old records of counted top-ups as change 7. The next wake of its CronJob starts it, up to an hour later, or the service within a minute where it starts the job itself, unless a pause withdraws it. What the job does now is shown above.',
    )
    expect(
      await job.findByText(
        /operator-kim asked for a pass Dec 26, 2026, 3:10 AM UTC: System fault: Compare after the restore\. The next wake of its CronJob starts it, up to an hour later, or the service within a minute where it starts the job itself\.$/,
      ),
    ).toBeInTheDocument()
    expect(job.queryByText(/a minute later at most/)).not.toBeInTheDocument()
  })

  test('shows the last pass that ended with who started it, how it ended and how long it took', async () => {
    const ended = { runId: 11, startedAt: '2026-12-26T03:00:01.000Z', endedAt: '2026-12-26T03:02:06.400Z', startedBy: 'TIMER', result: 'PASS', stopped: false, failure: null }
    fakeRoutes({
      ...routesOf('VIEWER', { ...idle, lastRun: ended, overdueSlotAt: null }),
      [paymentJobs]: jobs({ ...ofThePayments, lastRun: { ...ended, runId: 4, startedBy: 'STAFF', result: 'INCOMPLETE', stopped: true, endedAt: '2026-12-26T03:00:01.300Z' } }),
      [remittanceJobs]: jobs({ ...ofTheRemittances, lastRun: { ...ended, result: 'MISMATCH', endedAt: '2026-12-26T04:01:03.000Z' } }),
      [moneyQueryJobs]: jobs({ ...ofTheDeletion, lastRun: { ...ended, result: 'FAILED', failure: 'relation "outlast_inbox" does not exist', endedAt: '2026-12-26T03:00:09.000Z' } }),
    })
    renderApp(page)

    const lastOf = async (title: string) => (await (await region(title)).findByText('Last pass that ended')).nextElementSibling
    expect(await lastOf('Check of the top-ups against the ledger')).toHaveTextContent(
      'Agreed with the ledger Pass 11, started Dec 26, 2026, 3:00 AM UTC by the timer, ended Dec 26, 2026, 3:02 AM UTC after 2 minutes 5 seconds.',
    )
    expect(await lastOf('Check of the payments against the ledger')).toHaveTextContent(
      'Stopped before its end Pass 4, started Dec 26, 2026, 3:00 AM UTC by a staff member, ended Dec 26, 2026, 3:00 AM UTC after less than a second. A pause or the end of its process stopped it, and it is not complete.',
    )
    expect(await lastOf('Check of the remittances against the ledger')).toHaveTextContent(
      'Found a difference Pass 11, started Dec 26, 2026, 3:00 AM UTC by the timer, ended Dec 26, 2026, 4:01 AM UTC after 1 hour 1 minute.',
    )
    expect(await lastOf('Deletion of the old records of counted top-ups')).toHaveTextContent(
      'Failed Pass 11, started Dec 26, 2026, 3:00 AM UTC by the timer, ended Dec 26, 2026, 3:00 AM UTC after 8 seconds. It failed: relation "outlast_inbox" does not exist',
    )
    expect((await checkOfThePayments()).getByRole('link', { name: 'Passes of this check' })).toHaveAttribute('href', '/payment-ledger-check')
  })

  test('says of a job whose pass did not start ten minutes into its slot that it is overdue, and where to look', async () => {
    const overdue = { states: ['OVERDUE'], lastRun: null, overdueSlotAt: '2026-12-26T03:00:00.000Z' }
    fakeRoutes({
      ...routesOf('VIEWER', { ...idle, ...overdue }),
      [moneyQueryJobs]: jobs({ ...ofTheDeletion, ...overdue, states: ['RUN_ASKED', 'OVERDUE'], runAsked: asked, overdueSlotAt: '2026-12-26T03:05:00.000Z' }),
    })
    renderApp(page)

    const check = await checkOfTheTopUps()
    expect(await check.findByText('Overdue')).toBeInTheDocument()
    expect(
      check.getByText(
        'No pass started in the slot that began Dec 26, 2026, 3:00 AM UTC, and a pass starts within 10 minutes of its slot. Read the log of the worker of this check. Run now asks for a pass.',
      ),
    ).toBeInTheDocument()
    expect(check.queryByText(/The next pass starts in the slot/)).not.toBeInTheDocument()
    expect((await check.findByText('Last pass that ended')).nextElementSibling).toHaveTextContent('No pass has ended yet.')
    const deletion = await region('Deletion of the old records of counted top-ups')
    expect(
      await deletion.findByText(
        'No pass started in the slot that began Dec 26, 2026, 3:05 AM UTC, and a pass starts within 10 minutes of its slot. In a cluster read the CronJob of this job and the events of its last Job. Where the service starts the job itself, read its log.',
      ),
    ).toBeInTheDocument()
    expect(deletion.getByText('Run asked for')).toBeInTheDocument()
  })

  test('shows a job of a service that does not say its last pass or an overdue slot as before', async () => {
    fakeRoutes({ ...routesOf('VIEWER'), [paymentJobs]: jobs({ ...ofThePayments, states: ['OVERDUE'] }) })
    renderApp(page)

    const check = await checkOfTheTopUps()
    expect(await check.findByText(/The next pass starts in the slot that begins Dec 26, 2026, 4:00 AM UTC/)).toBeInTheDocument()
    expect(check.queryByText('Last pass that ended')).not.toBeInTheDocument()
    expect(check.getByText('Next slot begins')).toBeInTheDocument()
    const late = await checkOfThePayments()
    expect(
      await late.findByText('No pass started in the slot of now, and a pass starts within 10 minutes of its slot. Read the log of the worker of this check. Run now asks for a pass.'),
    ).toBeInTheDocument()
  })

  test('shows the check of the remittances between the two others and asks remittance-service for its run', async () => {
    const { received } = changingRoutes({ ...routesOf('OPERATOR'), [runOfTheRemittances]: { body: { change: asked, job: { ...ofTheRemittances, states: ['RUN_ASKED'], runAsked: asked } } } })
    const user = renderApp(page)

    const job = await region('Check of the remittances against the ledger')
    expect(job.getByText('remittance-service, every hour at minute 15')).toBeInTheDocument()
    expect(job.getByRole('link', { name: 'Passes of this check' })).toHaveAttribute('href', '/remittance-ledger-check')
    expect(screen.getAllByRole('heading', { level: 2 }).map((heading) => heading.textContent)).toEqual([
      'Check of the top-ups against the ledger',
      'Check of the remittances against the ledger',
      'Check of the payments against the ledger',
      'Deletion of the old records of counted top-ups',
      'Notices of confirmed bank accounts',
      'Payments of the payout batches',
    ])
    await user.click(await job.findByRole('button', { name: 'Run now' }))
    await givesAReason(user, 'the run of the check of the remittances', 'Compare after the restore')
    await user.click(screen.getByRole('button', { name: 'Ask for the run' }))

    expect(await job.findByRole('status')).toHaveTextContent(/The server kept the request for a run of the check of the remittances as change 7/)
    expect(sentTo(received, runOfTheRemittances)).toHaveLength(1)
  })

  const stopping = { ...run, stopAskedByChange: 5 }
  const notHeld = { ...run, leasedBy: null, leasedUntil: null }

  test.each<[string, object, string[], RegExp[]]>([
    ['a run was asked for', { ...idle, states: ['RUN_ASKED'], runAsked: asked }, ['Run asked for'], [/operator-kim asked for a pass Dec 26, 2026, 3:10 AM UTC: System fault: Compare after the restore\. The next look of a worker starts it, a minute later at most/]],
    ['a pass runs', { ...idle, states: ['RUNNING'], openRun: run }, ['Running'], [/Pass 12, started Dec 26, 2026, 3:00 AM UTC by the timer, runs\. wallet-1 holds it until Dec 26, 2026, 3:24 AM UTC/]],
    ['a staff member started the pass', { ...idle, states: ['RUNNING'], openRun: { ...run, startedBy: 'STAFF' } }, ['Running'], [/started Dec 26, 2026, 3:00 AM UTC by a staff member, runs/]],
    ['a pass is between two turns', { ...idle, states: ['WAITING'], openRun: notHeld }, ['Between two turns'], [/Pass 12, started .* by the timer, is open and no instance holds it now, as between two turns\. It last moved Dec 26, 2026, 3:19 AM UTC/]],
    ['a pass does not move', { ...idle, states: ['STALLED'], openRun: notHeld }, ['Not moving'], [/Pass 12, started .* by the timer, has not moved since Dec 26, 2026, 3:19 AM UTC\. A pass that waits for the ledger reads the same/]],
    ['a pause is in force', paused, ['Paused'], [/Paused until Dec 26, 2026, 9:00 AM UTC by admin-lee, Dec 26, 2026, 3:10 AM UTC: System fault: The ledger is restored, reference INC-9\. No pass starts before then/]],
    [
      'a pause stops the open pass',
      { ...idle, states: ['PAUSED', 'STOPPING'], paused: pause, openRun: stopping },
      ['Paused', 'Stopping'],
      [/Paused until Dec 26, 2026, 9:00 AM UTC by admin-lee/, /Pass 12, started .* by the timer, was asked to stop\. It ends as not complete after the step it is in/],
    ],
    ['a pause is in force while a pass runs on', { ...idle, states: ['PAUSED', 'RUNNING'], paused: pause, openRun: run }, ['Paused', 'Running'], [/Paused until/, /Pass 12, .* runs\. wallet-1 holds it/]],
    ['a pause and a pass that does not move', { ...idle, states: ['PAUSED', 'STALLED'], paused: pause, openRun: notHeld }, ['Paused', 'Not moving'], [/Paused until/, /has not moved since/]],
    ['a pause and a pass between two turns', { ...idle, states: ['PAUSED', 'WAITING'], paused: pause, openRun: notHeld }, ['Paused', 'Between two turns'], [/Paused until/, /as between two turns/]],
    [
      'the stopped pass is still open after the resume',
      { ...idle, states: ['STOPPING'], openRun: stopping },
      ['Stopping'],
      [/was asked to stop\. It ends as not complete after the step it is in\. No run can be asked for before it ended/],
    ],
    ['a state this page does not know', { ...idle, states: ['SOMETHING_NEW'] }, ['SOMETHING_NEW'], []],
  ])('says in words what the job does: %s', async (_, job, badges, said) => {
    fakeRoutes(routesOf('VIEWER', job))
    renderApp(page)

    const shown = await checkOfTheTopUps()
    expect(within(shown.getByRole('list', { name: 'States of the check of the top-ups' })).getAllByRole('listitem').map((item) => item.textContent)).toEqual(badges)
    for (const words of said) expect(shown.getByText(words)).toBeInTheDocument()
    expect(shown.getByText('Dec 26, 2026, 4:00 AM UTC')).toBeInTheDocument()
    expect(shown.getByText('Dec 26, 2026, 3:20 AM UTC')).toBeInTheDocument()
  })

  test.each<[string, object, string[]]>([
    ['is paused', paused, ['Resume', 'Change the end']],
    ['has an open pass', { ...idle, states: ['WAITING'], openRun: notHeld }, ['Pause']],
    ['has a run asked for', { ...idle, states: ['RUN_ASKED'], runAsked: asked }, ['Pause']],
    ['is paused with a pass that stops', { ...idle, states: ['PAUSED', 'STOPPING'], paused: pause, openRun: stopping }, ['Resume', 'Change the end']],
  ])('offers an admin only what the job can take when it %s', async (_, job, buttons) => {
    fakeRoutes(routesOf('ADMIN', job))
    renderApp(page)

    const shown = await checkOfTheTopUps()
    expect(shown.getAllByRole('button').map((button) => button.textContent)).toEqual(buttons)
  })

  test('lets an admin give a pause in force another end without a resume between', async () => {
    const longer = { ...pause, changeId: 9, pausedUntil: '2026-12-27T09:00:00.000Z' }
    const { received, change } = changingRoutes({
      ...routesOf('ADMIN', paused),
      [pauseRoute]: { body: { change: longer, job: { ...paused, paused: longer } } },
    })
    const user = renderApp(page)

    const job = await checkOfTheTopUps()
    await user.click(await job.findByRole('button', { name: 'Change the end' }))
    expect(job.getByText(/The check is paused until Dec 26, 2026, 9:00 AM UTC\. The end you give takes the place of that one, and the check stays paused in between/)).toBeInTheDocument()
    await givesAReason(user, 'the pause of the check of the top-ups')
    await user.type(screen.getByLabelText('Pause the check of the top-ups until (UTC)'), '2026-12-27T09:00')
    change({ [walletJobs]: jobs({ ...paused, paused: longer }) })
    await user.click(screen.getByRole('button', { name: 'Send the pause' }))

    expect(await job.findByRole('status')).toHaveTextContent(/The server kept the pause .* until Dec 27, 2026, 9:00 AM UTC as change 9/)
    const sent = sentTo(received, pauseRoute)
    expect(sent).toHaveLength(1)
    expect(jsonBody(sent[0])).toMatchObject({ until: '2026-12-27T09:00:00Z', reason: 'The ledger is restored', reference: 'INC-9' })
    expect(sentTo(received, resumeRoute)).toHaveLength(0)
  })

  test('shows the jobs of a service that answers while another does not', async () => {
    fakeRoutes({ ...routesOf(), [walletJobs]: { status: 503, text: 'no healthy upstream' } })
    renderApp(page)

    expect(await (await checkOfThePayments()).findByRole('button', { name: 'Run now' })).toBeInTheDocument()
    const silent = await region('Jobs of wallet-service')
    expect(await silent.findByRole('alert')).toHaveTextContent(/HTTP 503/)
    expect(silent.getByText(/The jobs of wallet-service could not be read\. What the other services answered is shown/)).toBeInTheDocument()
    expect(screen.queryByRole('region', { name: 'Check of the top-ups against the ledger' })).not.toBeInTheDocument()
  })

  test('lists what staff did with a job, newest first, and pages through it', async () => {
    const withdrew = { ...pause, changeId: 8, withdrewChange: 7 }
    const { received } = changingRoutes({ ...routesOf('VIEWER'), [walletChanges]: { body: { changes: [withdrew, asked, resume], nextBefore: 6 } } })
    const user = renderApp(page)

    const job = await checkOfTheTopUps()
    const rows = (await job.findAllByRole('row')).slice(1).map((row) => row.textContent)
    expect(rows).toEqual([
      expect.stringMatching(/Dec 26, 2026, 3:10 AM UTC.*Paused until Dec 26, 2026, 9:00 AM UTC, and withdrew the run asked for by change 7.*admin-lee.*System fault: The ledger is restored, reference INC-9/),
      expect.stringMatching(/Asked for a run.*operator-kim.*System fault: Compare after the restore$/),
      expect.stringMatching(/Resumed.*operator-kim.*System fault: The restore ended$/),
    ])
    await user.click(job.getByRole('button', { name: 'Older' }))
    await waitFor(() => {
      expect(received.map((request) => `${request.method} ${request.url}`)).toContain(`${walletChanges}?before=6`)
    })
  })

  test('says before a pause what it means, and pauses with a key of its own', async () => {
    const { received, change } = changingRoutes({ ...routesOf(), [pauseRoute]: { body: { change: pause, job: paused } } })
    const user = renderApp(page)

    const job = await checkOfTheTopUps()
    await user.click(await job.findByRole('button', { name: 'Pause' }))
    for (const words of [
      /While the check is paused, nothing compares the top-ups with the ledger/,
      /After two hours without a pass that ended, the alert of this check fires, and the pause does not silence it/,
      /The pause holds no payout to a merchant, no top-up and no payment back/,
      /A pass the pause stopped does not come back with the resume/,
    ]) {
      expect(job.getByText(words)).toBeInTheDocument()
    }
    expect(job.getByRole('button', { name: 'Send the pause' })).toBeDisabled()
    change({ [walletJobs]: jobs(paused), [walletChanges]: changes(pause) })
    await givesAReason(user, 'the pause of the check of the top-ups')
    await user.type(screen.getByLabelText('Pause the check of the top-ups until (UTC)'), '2026-12-26T09:00')
    await user.click(screen.getByRole('button', { name: 'Send the pause' }))

    expect(await job.findByRole('status')).toHaveTextContent(
      'The server kept the pause of the check of the top-ups until Dec 26, 2026, 9:00 AM UTC as change 5. A pass that was open ends as not complete after the step it is in. What the check does now is shown above.',
    )
    const [sent] = sentTo(received, pauseRoute)
    expect(jsonBody(sent)).toEqual({
      reasonCode: 'SYSTEM_FAULT',
      reason: 'The ledger is restored',
      reference: 'INC-9',
      until: '2026-12-26T09:00:00Z',
      requestKey: expect.stringMatching(/^[0-9a-f-]{36}$/) as string,
    })
    expect(await job.findByRole('button', { name: 'Resume' })).toBeInTheDocument()
    expect(job.queryByRole('button', { name: 'Send the pause' })).not.toBeInTheDocument()
  })

  test('resumes, and says that the stopped pass does not come back', async () => {
    const { received } = changingRoutes({ ...routesOf('OPERATOR', paused), [resumeRoute]: { body: { change: resume, job: idle } } })
    const user = renderApp(page)

    await resumes(user)

    expect(await (await checkOfTheTopUps()).findByRole('status')).toHaveTextContent(
      'The server kept the resume of the check of the top-ups as change 6. A pass the pause stopped does not come back, and its slot gets no second pass by the timer. Press Run now to compare now. What the check does now is shown above.',
    )
    expect(jsonBody(sentTo(received, resumeRoute)[0])).toEqual({
      reasonCode: 'SYSTEM_FAULT',
      reason: 'The restore ended',
      reference: 'INC-9',
      requestKey: expect.stringMatching(/^[0-9a-f-]{36}$/) as string,
    })
  })

  test('asks for a run of the job of the service it is pressed in', async () => {
    const { received } = changingRoutes({ ...routesOf('OPERATOR'), [runOfThePayments]: { body: { change: asked, job: { ...ofThePayments, states: ['RUN_ASKED'], runAsked: asked } } } })
    const user = renderApp(page)

    const job = await checkOfThePayments()
    await user.click(await job.findByRole('button', { name: 'Run now' }))
    await givesAReason(user, 'the run of the check of the payments', 'Compare after the restore')
    await user.click(screen.getByRole('button', { name: 'Ask for the run' }))

    expect(await job.findByRole('status')).toHaveTextContent('The server kept the request for a run of the check of the payments as change 7. The next look of a worker starts it, a minute later at most, unless a pause withdraws it. What the check does now is shown above.')
    expect(sentTo(received, runOfThePayments)).toHaveLength(1)
    expect(sentTo(received, runRoute)).toHaveLength(0)
  })

  test.each<[string, (user: User) => Promise<void>, string, Reply, RegExp]>([
    ['a pause that ends too late or in the past', pauses, pauseRoute, refusal(400, 'PAUSE_TOO_LONG'), /The end of a pause has to be later than now and at most seven days from now, by the clock of the server, so nothing was paused/],
    ['a pause whose end the server cannot read', pauses, pauseRoute, refusal(400, 'INVALID_PAUSE_UNTIL'), /The server could not read the end of the pause, so nothing was paused/],
    ['a pause of a job that is paused', pauses, pauseRoute, refusal(409, 'JOB_PAUSED'), /A pause is in force, so nothing changed\. The page shows who paused the job and until when/],
    ['a run of a job that is paused', asksForARun, runRoute, refusal(409, 'JOB_PAUSED'), /A pause is in force, so nothing changed/],
    ['a run while a pass is open', asksForARun, runRoute, refusal(409, 'JOB_RUNNING'), /A pass is open, so no run was asked for\. A pass a pause stopped stays open until its step ended: ask again a minute later/],
    ['a key the server keeps for another request', asksForARun, runRoute, refusal(409, 'REQUEST_KEY_REUSED'), /The server keeps another request under the key of this one, so nothing changed\. Send it again: it goes with a new key/],
    ['a key the server does not take', asksForARun, runRoute, refusal(400, 'INVALID_REQUEST_KEY'), /Nothing changed\. Said by the server\./],
    ['a reason the server misses', asksForARun, runRoute, refusal(400, 'REVIEW_REASON_REQUIRED'), /Nothing changed\. Said by the server\./],
    ['a job the service does not know', asksForARun, runRoute, refusal(404, 'JOB_NOT_FOUND'), /wallet-service does not know this job, so nothing changed/],
    ['a staff member without a name', asksForARun, runRoute, refusal(403, 'STAFF_NOT_NAMED'), /Your account may not do this, so nothing changed/],
    ['a role the gateway refuses', pauses, pauseRoute, { status: 403, text: 'RBAC: access denied' }, /Your account may not do this, so nothing changed/],
  ])('shows the refusal of %s and keeps what was typed', async (_, acts, route, reply, said) => {
    const { received } = changingRoutes({ ...routesOf(), [route]: reply })
    const user = renderApp(page)

    await acts(user)

    const job = await checkOfTheTopUps()
    expect(await job.findByRole('alert')).toHaveTextContent(said)
    expect(job.queryByRole('status')).not.toBeInTheDocument()
    expect(sentTo(received, route)).toHaveLength(1)
    expect(screen.getByLabelText(/^Reason for the/)).not.toHaveValue('')
  })

  test('shows the refusal of a resume where no pause is in force', async () => {
    changingRoutes({ ...routesOf('OPERATOR', paused), [resumeRoute]: refusal(409, 'JOB_NOT_PAUSED') })
    const user = renderApp(page)

    await resumes(user)

    expect(await (await checkOfTheTopUps()).findByRole('alert')).toHaveTextContent(
      /No pause is in force, also when its end has passed, so there was nothing to resume/,
    )
  })

  test('sends a refused request again with another key', async () => {
    const { received, change } = changingRoutes({ ...routesOf(), [pauseRoute]: refusal(400, 'PAUSE_TOO_LONG') })
    const user = renderApp(page)

    await pauses(user, '2027-02-01T00:00')
    const job = await checkOfTheTopUps()
    await job.findByRole('alert')
    change({ [pauseRoute]: { body: { change: pause, job: paused } } })
    const until = screen.getByLabelText('Pause the check of the top-ups until (UTC)')
    await user.clear(until)
    await user.type(until, '2026-12-26T09:00')
    await user.click(screen.getByRole('button', { name: 'Send the pause' }))

    await job.findByRole('status')
    const [first, second] = sentTo(received, pauseRoute).map((request) => jsonBody(request) as { requestKey: string; until: string })
    expect(second?.until).toBe('2026-12-26T09:00:00Z')
    expect(second?.requestKey).not.toBe(first?.requestKey)
  })

  test.each<[string, Reply]>([
    ['no answer arrived', 'unreachable'],
    ['the gateway answered for the service', { status: 504, text: 'upstream request timeout' }],
    ['the service failed', { status: 500, body: { error: 'INTERNAL', message: 'The database did not answer.' } }],
  ])('sends the same request with the same key again when %s', async (_, reply) => {
    const { received, change } = changingRoutes({ ...routesOf(), [pauseRoute]: reply })
    const user = renderApp(page)

    await pauses(user)

    const job = await checkOfTheTopUps()
    expect(await job.findByRole('alert')).toHaveTextContent(
      /No answer says what happened, so it is not known whether the server kept this\. Send the same request again: the server keeps it once/,
    )
    expect(screen.getByLabelText('Reason for the pause of the check of the top-ups')).toBeDisabled()
    expect(screen.getByLabelText('Pause the check of the top-ups until (UTC)')).toBeDisabled()
    change({ [pauseRoute]: { body: { change: pause, job: paused } }, [walletJobs]: jobs(paused) })
    await user.click(job.getByRole('button', { name: 'Send the same request again' }))

    expect(await job.findByRole('status')).toHaveTextContent(/The server kept the pause .* until Dec 26, 2026, 9:00 AM UTC as change 5/)
    const sent = sentTo(received, pauseRoute).map((request) => jsonBody(request))
    expect(sent).toHaveLength(2)
    expect(sent[1]).toEqual(sent[0])
  })

  test('keeps the request that was sent while the page reads the job again as paused', async () => {
    const { received, change } = changingRoutes({ ...routesOf(), [pauseRoute]: 'unreachable' })
    const user = renderApp(page)

    const job = await checkOfTheTopUps()
    await user.click(await job.findByRole('button', { name: 'Pause' }))
    await givesAReason(user, 'the pause of the check of the top-ups')
    await user.type(screen.getByLabelText('Pause the check of the top-ups until (UTC)'), '2026-12-26T09:00')
    change({ [walletJobs]: jobs(paused) })
    await user.click(screen.getByRole('button', { name: 'Send the pause' }))

    expect(await job.findByText(/Paused until Dec 26, 2026, 9:00 AM UTC by admin-lee/)).toBeInTheDocument()
    change({ [pauseRoute]: { body: { change: pause, job: paused } } })
    await user.click(job.getByRole('button', { name: 'Send the same request again' }))

    await job.findByRole('status')
    const [first, second] = sentTo(received, pauseRoute).map((request) => jsonBody(request) as { requestKey: string })
    expect(second?.requestKey).toBe(first?.requestKey)
  })

  test('does not call a check paused when the pause that is sent again was lifted by another in between', async () => {
    const { change } = changingRoutes({ ...routesOf(), [pauseRoute]: 'unreachable' })
    const user = renderApp(page)

    await pauses(user)
    const job = await checkOfTheTopUps()
    const again = await job.findByRole('button', { name: 'Send the same request again' })
    change({ [pauseRoute]: { body: { change: pause, job: idle } }, [walletChanges]: changes(resume, pause) })
    await user.click(again)

    const kept = await job.findByRole('status')
    expect(kept).toHaveTextContent(/The server kept the pause .* as change 5\..* What the check does now is shown above/)
    expect(kept).not.toHaveTextContent(/is paused/)
    expect(job.getByText('Waits for its slot')).toBeInTheDocument()
    expect(await job.findByRole('row', { name: /Resumed.*operator-kim/ })).toBeInTheDocument()
  })

  test('sends nothing twice while the answer is on its way', async () => {
    const held = heldReply()
    const { received } = changingRoutes({ ...routesOf(), [pauseRoute]: held.reply })
    const user = renderApp(page)

    await pauses(user)

    const job = await checkOfTheTopUps()
    await waitFor(() => {
      expect(job.getByRole('button', { name: 'Send the pause' })).toBeDisabled()
    })
    held.release({ body: { change: pause, job: paused } })
    await job.findByRole('status')
    expect(sentTo(received, pauseRoute)).toHaveLength(1)
  })

  test('closes the form without sending anything', async () => {
    const { received } = changingRoutes(routesOf())
    const user = renderApp(page)

    const job = await checkOfTheTopUps()
    await user.click(await job.findByRole('button', { name: 'Pause' }))
    await user.click(job.getByRole('button', { name: 'Cancel' }))

    expect(job.queryByLabelText(/^Reason for/)).not.toBeInTheDocument()
    expect(job.getByRole('button', { name: 'Pause' })).toBeInTheDocument()
    expect(received.filter((request) => request.method === 'POST' && request.url.startsWith('/api/'))).toHaveLength(0)
  })
})

describe('the scheduled jobs while another acts on them', () => {
  beforeEach(() => {
    vi.useFakeTimers({ shouldAdvanceTime: true })
  })

  afterEach(() => {
    vi.useRealTimers()
  })

  test('shows who lifted a pause together with the state it left', async () => {
    const { change } = changingRoutes({ ...routesOf('VIEWER', paused), [walletChanges]: changes(pause) })
    renderApp(page)
    const job = await checkOfTheTopUps()
    expect(await job.findByRole('row', { name: /Paused until.*admin-lee/ })).toBeInTheDocument()

    change({ [walletJobs]: jobs(idle), [walletChanges]: changes(resume, pause) })
    await vi.advanceTimersByTimeAsync(15_000)

    expect(await job.findByText('Waits for its slot')).toBeInTheDocument()
    expect(await job.findByRole('row', { name: /Resumed.*operator-kim.*The restore ended/ })).toBeInTheDocument()
  })
})
