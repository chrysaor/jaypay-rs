import { fakeRoutes, type ReceivedRequest, type Reply } from '@jaypay/api/testing'
import { screen, within } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, test, vi } from 'vitest'
import { renderApp, signedInAs, type TestRole } from '../test/render'

const listRoute = 'GET /api/event-flow/flows'
const detailPath = '/api/event-flow/flows/RECHARGE/saga-2'
const detailRoute = `GET ${detailPath}`

const started = '2026-11-26T01:02:03.000Z'

const running = {
  flowType: 'RECHARGE',
  flowId: 'saga-1',
  status: 'IN_PROGRESS',
  membershipId: '12',
  amount: 10000,
  startedAt: started,
  updatedAt: '2026-11-26T01:02:04.500Z',
  lastStep: 'BANK_CHARGED',
  failedStep: null,
  stepCount: 4,
}
const failed = {
  ...running,
  flowId: 'saga-2',
  status: 'FAILED',
  membershipId: '13',
  amount: 3000,
  lastStep: 'RECHARGE_FAILED',
  failedStep: 'BANK_CHARGED',
  stepCount: 5,
}
const succeeded = { ...running, flowId: 'saga-3', status: 'SUCCEEDED', membershipId: '14', lastStep: 'WALLET_INCREASED' }

function step(name: string, service: string, outcome: string, occurredAt: string, reason: string | null = null) {
  return { step: name, service, outcome, reason, occurredAt }
}

const failedSteps = [
  step('RECHARGE_REQUESTED', 'money-service', 'SUCCEEDED', '2026-11-26T01:02:03.000Z'),
  step('MEMBERSHIP_CHECKED', 'membership-service', 'SUCCEEDED', '2026-11-26T01:02:03.120Z'),
  step('BANK_CHARGED', 'banking-service', 'FAILED', '2026-11-26T01:02:04.520Z', 'The bank declined the charge.'),
]

function detail(flow: object, steps: ReturnType<typeof step>[]) {
  return { ...flow, flowId: 'saga-2', stepCount: steps.length, steps }
}

function detailRequests(requests: ReceivedRequest[]) {
  return requests.filter((r) => r.url === detailPath)
}

function many(count: number, membershipId = '12') {
  return Array.from({ length: count }, (_, index) => ({ ...running, flowId: `flow-${String(index + 1)}`, membershipId }))
}

function listRequests(requests: ReceivedRequest[]) {
  return requests.filter((r) => r.url === '/api/event-flow/flows' || r.url.startsWith('/api/event-flow/flows?'))
}

function flowRows() {
  return screen.getAllByRole('row').slice(1)
}

function timeline() {
  return within(screen.getByRole('list', { name: 'Steps' }))
}

function stepAt(index: number) {
  const item = timeline().getAllByRole('listitem')[index]
  if (!item) throw new Error(`The timeline has no step ${String(index + 1)}.`)
  return within(item)
}

describe('event flow', () => {
  test('lists recent flows and tells each status apart in words', async () => {
    fakeRoutes({ ...signedInAs(), [listRoute]: { body: [running, failed, succeeded] } })
    renderApp('/event-flow')

    const runningRow = within(await screen.findByRole('row', { name: /saga-1/ }))
    expect(runningRow.getByText('Top-up')).toBeInTheDocument()
    expect(runningRow.getByText('12')).toBeInTheDocument()
    expect(runningRow.getByText('₩10,000')).toBeInTheDocument()
    expect(runningRow.getByText('In progress')).toBeInTheDocument()
    expect(runningRow.getByText('Bank charged')).toBeInTheDocument()
    const failedRow = within(screen.getByRole('row', { name: /saga-2/ }))
    expect(failedRow.getByText('Failed')).toBeInTheDocument()
    expect(failedRow.getByText('Bank charged')).toBeInTheDocument()
    expect(failedRow.queryByText('Recharge failed')).not.toBeInTheDocument()
    const succeededRow = within(screen.getByRole('row', { name: /saga-3/ }))
    expect(succeededRow.getByText('Succeeded')).toBeInTheDocument()
    expect(succeededRow.getByText('Wallet increased')).toBeInTheDocument()
  })

  test('the status filter asks the server for that status only', async () => {
    const requests = fakeRoutes({
      ...signedInAs(),
      [listRoute]: { body: [running, failed] },
      [`${listRoute}?status=FAILED`]: { body: [failed] },
    })
    const user = renderApp('/event-flow')

    await screen.findByRole('row', { name: /saga-1/ })
    await user.selectOptions(screen.getByLabelText('Status'), 'Failed')

    await vi.waitFor(() => {
      expect(screen.queryByRole('row', { name: /saga-1/ })).not.toBeInTheDocument()
    })
    expect(screen.getByRole('row', { name: /saga-2/ })).toBeInTheDocument()
    expect(requests.some((r) => r.url === '/api/event-flow/flows?status=FAILED')).toBe(true)
  })

  test('the list tells top-ups, remittances, payments, settlements and refunds apart', async () => {
    fakeRoutes({
      ...signedInAs(),
      [listRoute]: {
        body: [
          running,
          { ...failed, flowType: 'REMITTANCE', flowId: 'remit-1', lastStep: 'SENDER_REFUNDED', failedStep: 'BANK_TRANSFERRED' },
          { ...succeeded, flowType: 'PAYMENT', flowId: 'pay-1', lastStep: 'PAYER_DEBITED' },
          { ...running, flowType: 'SETTLEMENT', flowId: 'settlement-7', lastStep: 'MERCHANT_PAID_OUT' },
          { ...succeeded, flowType: 'REFUND', flowId: 'refund-3', lastStep: 'PAYER_REFUNDED' },
        ],
      },
    })
    renderApp('/event-flow')

    const topUp = within(await screen.findByRole('row', { name: /saga-1/ }))
    expect(topUp.getByText('Top-up')).toBeInTheDocument()
    const remittance = within(screen.getByRole('row', { name: /remit-1/ }))
    expect(remittance.getByText('Remittance')).toBeInTheDocument()
    expect(remittance.getByText('Bank transfer')).toBeInTheDocument()
    const payment = within(screen.getByRole('row', { name: /pay-1/ }))
    expect(payment.getByText('Payment')).toBeInTheDocument()
    expect(payment.getByText('Payer debited')).toBeInTheDocument()
    const settlement = within(screen.getByRole('row', { name: /settlement-7/ }))
    expect(settlement.getByText('Settlement')).toBeInTheDocument()
    expect(settlement.getByText('Merchant paid out')).toBeInTheDocument()
    const refund = within(screen.getByRole('row', { name: /refund-3/ }))
    expect(refund.getByText('Refund')).toBeInTheDocument()
    expect(refund.getByText('Payer refunded')).toBeInTheDocument()
  })

  test('the type filter asks the server for that type and keeps the status', async () => {
    const payment = { ...failed, flowType: 'PAYMENT', flowId: 'pay-2', lastStep: 'PAYMENT_REQUESTED', failedStep: 'PAYMENT_REQUESTED' }
    const requests = fakeRoutes({
      ...signedInAs(),
      [listRoute]: { body: [running, failed, payment] },
      [`${listRoute}?status=FAILED`]: { body: [failed, payment] },
      [`${listRoute}?flowType=PAYMENT&status=FAILED`]: { body: [payment] },
    })
    const user = renderApp('/event-flow')

    await screen.findByRole('row', { name: /saga-1/ })
    await user.selectOptions(screen.getByLabelText('Status'), 'Failed')
    await user.selectOptions(screen.getByLabelText('Type'), 'Payment')

    await vi.waitFor(() => {
      expect(screen.queryByRole('row', { name: /saga-2/ })).not.toBeInTheDocument()
    })
    expect(screen.getByRole('row', { name: /pay-2/ })).toBeInTheDocument()
    expect(requests.some((r) => r.url === '/api/event-flow/flows?flowType=PAYMENT&status=FAILED')).toBe(true)
  })

  test('a filter that matches nothing says so', async () => {
    fakeRoutes({ ...signedInAs(), [listRoute]: { body: [] }, [`${listRoute}?flowType=SETTLEMENT`]: { body: [] } })
    renderApp('/event-flow?type=SETTLEMENT')

    expect(await screen.findByText('No flows match these filters.')).toBeInTheDocument()
    expect(screen.getByLabelText('Type')).toHaveValue('SETTLEMENT')
  })

  test('a remittance the bank refused shows the refund after the failed transfer', async () => {
    const remittancePath = '/api/event-flow/flows/REMITTANCE/remit-3'
    fakeRoutes({
      ...signedInAs(),
      [listRoute]: { body: [] },
      [`GET ${remittancePath}`]: {
        body: {
          ...failed,
          flowType: 'REMITTANCE',
          flowId: 'remit-3',
          lastStep: 'SENDER_REFUNDED',
          failedStep: 'BANK_TRANSFERRED',
          stepCount: 4,
          steps: [
            step('REMITTANCE_REQUESTED', 'remittance-service', 'SUCCEEDED', '2026-11-26T01:02:03.000Z'),
            step('SENDER_DEBITED', 'remittance-service', 'SUCCEEDED', '2026-11-26T01:02:03.050Z'),
            step('BANK_TRANSFERRED', 'remittance-service', 'FAILED', '2026-11-26T01:02:03.250Z', 'The bank refused the transfer'),
            step('SENDER_REFUNDED', 'remittance-service', 'SUCCEEDED', '2026-11-26T01:02:03.300Z'),
          ],
        },
      },
    })
    renderApp('/event-flow?flowType=REMITTANCE&flowId=remit-3')

    await screen.findByRole('list', { name: 'Steps' })
    expect(stepAt(0).getByText('Remittance requested')).toBeInTheDocument()
    expect(stepAt(1).getByText('Sender debited')).toBeInTheDocument()
    expect(stepAt(2).getByText('Bank transfer')).toBeInTheDocument()
    expect(stepAt(2).getByText('The bank refused the transfer')).toBeInTheDocument()
    expect(stepAt(3).getByText('Sender refunded')).toBeInTheDocument()
    expect(screen.getByText('Remittance', { selector: 'dd' })).toBeInTheDocument()
  })

  test('choosing a flow shows its steps with the service, the gap and why it failed', async () => {
    fakeRoutes({
      ...signedInAs(),
      [listRoute]: { body: [running, failed] },
      [detailRoute]: { body: detail(failed, failedSteps) },
    })
    const user = renderApp('/event-flow')

    await user.click(await screen.findByRole('link', { name: 'saga-2' }))

    await screen.findByRole('list', { name: 'Steps' })
    expect(timeline().getAllByRole('listitem')).toHaveLength(3)
    const requested = stepAt(0)
    expect(requested.getByText('Recharge requested')).toBeInTheDocument()
    expect(requested.getByText('money-service')).toBeInTheDocument()
    const checked = stepAt(1)
    expect(checked.getByText('Member checked')).toBeInTheDocument()
    expect(checked.getByText('membership-service')).toBeInTheDocument()
    expect(checked.getByText('+120 ms')).toBeInTheDocument()
    expect(checked.getByText('Succeeded')).toBeInTheDocument()
    const charged = stepAt(2)
    expect(charged.getByText('Bank charged')).toBeInTheDocument()
    expect(charged.getByText('banking-service')).toBeInTheDocument()
    expect(charged.getByText('+1.4 s')).toBeInTheDocument()
    expect(charged.getByText('Failed')).toBeInTheDocument()
    expect(charged.getByText('The bank declined the charge.')).toBeInTheDocument()
  })

  test('a flow a member page links to opens with its steps and links back to the member', async () => {
    fakeRoutes({
      ...signedInAs('VIEWER'),
      [listRoute]: { body: [] },
      [detailRoute]: { body: detail(failed, failedSteps) },
    })
    renderApp('/event-flow?flowType=RECHARGE&flowId=saga-2')

    expect(await screen.findByRole('list', { name: 'Steps' })).toBeInTheDocument()
    expect(screen.getByRole('link', { name: '13' })).toHaveAttribute('href', '/members/13')
  })

  test('a step the console does not know is shown by its code', async () => {
    fakeRoutes({
      ...signedInAs(),
      [listRoute]: { body: [] },
      [detailRoute]: {
        body: detail(succeeded, [step('POINTS_GRANTED', 'reward-service', 'SUCCEEDED', started)]),
      },
    })
    renderApp('/event-flow?flowType=RECHARGE&flowId=saga-2')

    expect(await screen.findByText('POINTS_GRANTED')).toBeInTheDocument()
  })

  test('a flow the server does not know shows its message', async () => {
    fakeRoutes({
      ...signedInAs(),
      [listRoute]: { body: [] },
      [detailRoute]: { status: 404, body: { error: 'FLOW_NOT_FOUND', message: 'No flow saga-2 of type RECHARGE.' } },
    })
    renderApp('/event-flow?flowType=RECHARGE&flowId=saga-2')

    expect(await screen.findByRole('alert')).toHaveTextContent('No flow saga-2 of type RECHARGE.')
  })

  test('an empty list says no flow has started', async () => {
    fakeRoutes({ ...signedInAs(), [listRoute]: { body: [] } })
    renderApp('/event-flow')

    expect(await screen.findByText('No flows have started yet.')).toBeInTheDocument()
  })

  test.each<TestRole>(['ADMIN', 'OPERATOR', 'VIEWER'])('%s finds the screen in the menu and can only read it', async (role) => {
    const requests = fakeRoutes({
      ...signedInAs(role),
      [listRoute]: { body: [failed] },
      [detailRoute]: { body: detail(failed, failedSteps) },
    })
    const user = renderApp('/members')

    const menu = within(await screen.findByRole('navigation', { name: 'Admin menu' }))
    await user.click(menu.getByRole('link', { name: 'Event flow' }))
    await user.click(await screen.findByRole('link', { name: 'saga-2' }))
    await screen.findByRole('list', { name: 'Steps' })

    expect(requests.filter((r) => r.url.startsWith('/api/')).every((r) => r.method === 'GET')).toBe(true)
  })
})

describe('the event flow search and pages', () => {
  test('a search by flow finds it among the rows the server sent, without asking again', async () => {
    const requests = fakeRoutes({ ...signedInAs(), [listRoute]: { body: [running, failed, succeeded] } })
    const user = renderApp('/event-flow')

    await user.type(await screen.findByLabelText('Flow or member ID'), 'SAGA-2')
    await user.click(screen.getByRole('button', { name: 'Search' }))

    await vi.waitFor(() => {
      expect(flowRows()).toHaveLength(1)
    })
    expect(screen.getByRole('link', { name: 'saga-2' })).toBeInTheDocument()
    expect(listRequests(requests)).toHaveLength(1)
  })

  test('a search link by member ID opens with the flows of that member only', async () => {
    fakeRoutes({
      ...signedInAs(),
      [listRoute]: { body: [running, failed, succeeded, { ...running, flowId: 'saga-4', membershipId: '130' }] },
    })
    renderApp('/event-flow?q=13')

    expect(await screen.findByRole('link', { name: 'saga-2' })).toBeInTheDocument()
    expect(flowRows()).toHaveLength(1)
    expect(screen.getByLabelText('Flow or member ID')).toHaveValue('13')
  })

  test('a search that finds no flow says so', async () => {
    fakeRoutes({ ...signedInAs(), [listRoute]: { body: [running, failed] } })
    renderApp('/event-flow?q=nothing')

    expect(await screen.findByText('No flow matches this search.')).toBeInTheDocument()
    expect(screen.queryByRole('table')).not.toBeInTheDocument()
    expect(screen.queryByRole('navigation', { name: 'Pages' })).not.toBeInTheDocument()
  })

  test('the pages hold 20 flows each, move forward and back, and stop at the first and the last', async () => {
    const requests = fakeRoutes({ ...signedInAs(), [listRoute]: { body: many(25) } })
    const user = renderApp('/event-flow')

    const pages = within(await screen.findByRole('navigation', { name: 'Pages' }))
    expect(pages.getByText('Page 1 of 2')).toBeInTheDocument()
    expect(pages.getByRole('button', { name: 'Previous' })).toBeDisabled()
    expect(flowRows()).toHaveLength(20)
    expect(screen.getByRole('link', { name: 'flow-20' })).toBeInTheDocument()

    await user.click(pages.getByRole('button', { name: 'Next' }))

    expect(await pages.findByText('Page 2 of 2')).toBeInTheDocument()
    expect(pages.getByRole('button', { name: 'Next' })).toBeDisabled()
    expect(flowRows()).toHaveLength(5)
    expect(screen.getByRole('link', { name: 'flow-21' })).toBeInTheDocument()

    await user.click(pages.getByRole('button', { name: 'Previous' }))

    expect(await pages.findByText('Page 1 of 2')).toBeInTheDocument()
    expect(flowRows()).toHaveLength(20)
    expect(listRequests(requests)).toHaveLength(1)
  })

  test('a change of a filter returns to the first page and keeps the search', async () => {
    fakeRoutes({
      ...signedInAs(),
      [listRoute]: { body: many(25) },
      [`${listRoute}?status=IN_PROGRESS`]: { body: many(25) },
    })
    const user = renderApp('/event-flow?q=flow&page=2')

    expect(await screen.findByText('Page 2 of 2')).toBeInTheDocument()
    await user.selectOptions(screen.getByLabelText('Status'), 'In progress')

    expect(await screen.findByText('Page 1 of 2')).toBeInTheDocument()
    expect(flowRows()).toHaveLength(20)
    expect(screen.getByLabelText('Flow or member ID')).toHaveValue('flow')
  })

  test('a new search returns to the first page and keeps the filters', async () => {
    const requests = fakeRoutes({
      ...signedInAs(),
      [`${listRoute}?status=IN_PROGRESS`]: { body: [...many(25, '7'), ...many(20, '8')] },
    })
    const user = renderApp('/event-flow?status=IN_PROGRESS&page=3')

    expect(await screen.findByText('Page 3 of 3')).toBeInTheDocument()
    await user.type(screen.getByLabelText('Flow or member ID'), '7')
    await user.click(screen.getByRole('button', { name: 'Search' }))

    expect(await screen.findByText('Page 1 of 2')).toBeInTheDocument()
    expect(screen.getByLabelText('Status')).toHaveValue('IN_PROGRESS')
    expect(listRequests(requests).map((r) => r.url)).toEqual(['/api/event-flow/flows?status=IN_PROGRESS'])
  })

  test('choosing a flow keeps the search and the page', async () => {
    fakeRoutes({
      ...signedInAs(),
      [listRoute]: { body: many(25) },
      'GET /api/event-flow/flows/RECHARGE/flow-22': { body: { ...detail(running, failedSteps.slice(0, 2)), flowId: 'flow-22' } },
    })
    const user = renderApp('/event-flow?q=flow&page=2')

    await user.click(await screen.findByRole('link', { name: 'flow-22' }))

    expect(await screen.findByRole('list', { name: 'Steps' })).toBeInTheDocument()
    expect(screen.getByText('Page 2 of 2')).toBeInTheDocument()
    expect(flowRows()).toHaveLength(5)
    expect(screen.getByLabelText('Flow or member ID')).toHaveValue('flow')
    expect(screen.getByRole('row', { name: /flow-22/ })).toHaveAttribute('aria-current', 'true')
  })

  test('the pages keep the chosen flow open', async () => {
    fakeRoutes({
      ...signedInAs(),
      [listRoute]: { body: many(25) },
      [detailRoute]: { body: detail(failed, failedSteps) },
    })
    const user = renderApp('/event-flow?flowType=RECHARGE&flowId=saga-2')

    await screen.findByRole('list', { name: 'Steps' })
    await user.click(await screen.findByRole('button', { name: 'Next' }))

    expect(await screen.findByText('Page 2 of 2')).toBeInTheDocument()
    expect(screen.getByRole('list', { name: 'Steps' })).toBeInTheDocument()
  })

  test('a page past the last says so and leads to the last page', async () => {
    fakeRoutes({ ...signedInAs(), [listRoute]: { body: many(25) } })
    const user = renderApp('/event-flow?page=5')

    expect(await screen.findByText(/There is no page 5\. The list ends at page 2\./)).toBeInTheDocument()
    expect(screen.queryByRole('table')).not.toBeInTheDocument()

    await user.click(screen.getByRole('button', { name: 'Go to page 2' }))

    expect(await screen.findByText('Page 2 of 2')).toBeInTheDocument()
    expect(flowRows()).toHaveLength(5)
  })
})

describe('event flow polling', () => {
  beforeEach(() => {
    vi.useFakeTimers({ shouldAdvanceTime: true })
  })

  afterEach(() => {
    vi.useRealTimers()
  })

  test('the list refreshes on its own', async () => {
    const routes: Record<string, Reply> = { ...signedInAs(), [listRoute]: { body: [running] } }
    fakeRoutes(routes)
    renderApp('/event-flow')
    await screen.findByRole('row', { name: /saga-1/ })

    routes[listRoute] = { body: [failed, running] }
    await vi.advanceTimersByTimeAsync(5000)

    expect(await screen.findByRole('row', { name: /saga-2/ })).toBeInTheDocument()
  })

  test('a refresh keeps the page that is open', async () => {
    const routes: Record<string, Reply> = { ...signedInAs(), [listRoute]: { body: many(25) } }
    fakeRoutes(routes)
    renderApp('/event-flow?page=2')
    expect(await screen.findByRole('link', { name: 'flow-21' })).toBeInTheDocument()

    routes[listRoute] = { body: [{ ...failed, flowId: 'newest' }, ...many(25)] }
    await vi.advanceTimersByTimeAsync(5000)

    expect(await screen.findByRole('link', { name: 'flow-20' })).toBeInTheDocument()
    expect(screen.getByText('Page 2 of 2')).toBeInTheDocument()
    expect(screen.queryByRole('link', { name: 'newest' })).not.toBeInTheDocument()
    expect(flowRows()).toHaveLength(6)
  })

  test('a flow in progress shows a new step without a reload', async () => {
    const inProgress = detail(running, failedSteps.slice(0, 2))
    const routes: Record<string, Reply> = {
      ...signedInAs(),
      [listRoute]: { body: [] },
      [detailRoute]: { body: inProgress },
    }
    fakeRoutes(routes)
    renderApp('/event-flow?flowType=RECHARGE&flowId=saga-2')
    await screen.findByText('Member checked')
    expect(timeline().getAllByRole('listitem')).toHaveLength(2)

    routes[detailRoute] = {
      body: { ...inProgress, steps: [...inProgress.steps, step('BANK_CHARGED', 'banking-service', 'SUCCEEDED', '2026-11-26T01:02:04.520Z')] },
    }
    await vi.advanceTimersByTimeAsync(2000)

    expect(await timeline().findByText('Bank charged')).toBeInTheDocument()
    expect(timeline().getAllByRole('listitem')).toHaveLength(3)
  })

  test('a finished flow is not asked for again', async () => {
    const requests = fakeRoutes({
      ...signedInAs(),
      [listRoute]: { body: [] },
      [detailRoute]: { body: detail(failed, failedSteps) },
    })
    renderApp('/event-flow?flowType=RECHARGE&flowId=saga-2')
    await screen.findByText('The bank declined the charge.')

    await vi.advanceTimersByTimeAsync(10000)

    expect(detailRequests(requests)).toHaveLength(1)
  })
})
