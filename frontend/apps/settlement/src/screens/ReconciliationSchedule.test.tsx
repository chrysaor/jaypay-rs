import { fakeRoutes, jsonBody } from '@jaypay/api/testing'
import { screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, test } from 'vitest'
import { renderApp, signedInAs } from '../test/render'

const scheduleRoute = 'GET /api/payment/settlement/merchant-reconciliation/schedule'
const changeScheduleRoute = 'PUT /api/payment/settlement/merchant-reconciliation/schedule'
const scheduleChangesRoute = 'GET /api/payment/settlement/merchant-reconciliation/schedule/changes?size=50'

const schedule = {
  everySeconds: 3600,
  changedAt: null,
  checkedAt: '2026-12-07T01:00:00.000Z',
  dueAt: '2026-12-07T02:00:00.000Z',
}
const scheduleChange = {
  everySecondsBefore: 300,
  everySecondsAfter: 3600,
  reasonCode: 'OTHER',
  reason: 'The owner set an hour',
  reference: 'TICKET-283',
  staff: 'operator-kim',
  changedAt: '2026-12-07T00:30:00.000Z',
}

describe('the reconciliation schedule', () => {
  test('shows the schedule of the reconciliation of each merchant and its changes without a change for a settlement viewer', async () => {
    fakeRoutes({
      ...signedInAs('settlement-viewer'),
      [scheduleRoute]: { body: schedule },
      [scheduleChangesRoute]: { body: { changes: [scheduleChange], nextBefore: null } },
    })
    renderApp('/reconciliation-schedule')

    const row = within(await screen.findByRole('row', { name: /operator-kim/ }))
    expect(screen.getAllByText('1 h')).toHaveLength(2)
    expect(row.getByText('5 min')).toBeInTheDocument()
    expect(row.getByText('Other')).toBeInTheDocument()
    expect(row.getByText('The owner set an hour')).toBeInTheDocument()
    expect(row.getByText('TICKET-283')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Change the schedule' })).not.toBeInTheDocument()
  })
  test('a change of the schedule waits for a new value in range and a reason and sends them with the reason code and the reference', async () => {
    const received = fakeRoutes({
      ...signedInAs('settlement-manager'),
      [scheduleRoute]: { body: schedule },
      [scheduleChangesRoute]: { body: { changes: [], nextBefore: null } },
      [changeScheduleRoute]: { body: { ...schedule, everySeconds: 600, changedAt: '2026-12-07T01:30:00.000Z' } },
    })
    renderApp('/reconciliation-schedule')
    const user = userEvent.setup()

    const change = await screen.findByRole('button', { name: 'Change the schedule' })
    expect(screen.getByText('The schedule has not been changed.')).toBeInTheDocument()
    await user.type(screen.getByLabelText('Reason for the schedule'), ' Mismatches must show sooner ')
    expect(change).toBeDisabled()
    const seconds = screen.getByLabelText('Seconds between reconciliations')
    await user.clear(seconds)
    await user.type(seconds, '59')
    expect(change).toBeDisabled()
    await user.clear(seconds)
    await user.type(seconds, '600')
    await user.selectOptions(screen.getByLabelText('Reason code for the schedule'), 'CUSTOMER_REQUEST')
    await user.type(screen.getByLabelText('Reference for the schedule'), 'CASE-9')
    await user.click(change)

    expect(await screen.findByRole('status')).toHaveTextContent(
      'The payments of each merchant are now reconciled every 10 min.',
    )
    const sent = received.find((request) => `${request.method} ${request.url}` === changeScheduleRoute)
    expect(jsonBody(sent)).toEqual({
      everySeconds: 600,
      reasonCode: 'CUSTOMER_REQUEST',
      reason: 'Mismatches must show sooner',
      reference: 'CASE-9',
    })
  })

  test('the changes of the schedule page newest first and the page stays in the address', async () => {
    fakeRoutes({
      ...signedInAs('settlement-viewer'),
      [scheduleRoute]: { body: schedule },
      [scheduleChangesRoute]: { body: { changes: [scheduleChange], nextBefore: '1765067400000000.7' } },
      [`${scheduleChangesRoute}&before=1765067400000000.7`]: {
        body: { changes: [{ ...scheduleChange, staff: 'operator-lee' }], nextBefore: null },
      },
    })
    renderApp('/reconciliation-schedule')
    const user = userEvent.setup()

    await screen.findByRole('row', { name: /operator-kim/ })
    await user.click(screen.getByRole('button', { name: 'Older' }))

    expect(await screen.findByRole('row', { name: /operator-lee/ })).toBeInTheDocument()
    expect(screen.queryByRole('row', { name: /operator-kim/ })).not.toBeInTheDocument()
    expect(screen.getByText('Page 2')).toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: 'Newest' }))
    expect(await screen.findByRole('row', { name: /operator-kim/ })).toBeInTheDocument()
  })
})
