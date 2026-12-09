import { fakeRoutes, jsonBody } from '@jaypay/api/testing'
import { screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, test } from 'vitest'
import { renderApp, signedInAs } from '../test/render'

const listRoute = 'GET /api/money/money/reviews'
const askRoute = 'POST /api/money/money/reviews/r-1/ask-again'
const resolveRoute = 'POST /api/money/money/reviews/r-1/resolve'

const review = {
  requestId: 'r-1',
  membershipId: '7',
  amount: 700,
  state: 'ROLLBACK_UNCONFIRMED',
  reviewNeededAt: '2026-12-06T01:00:00.000Z',
  ageSeconds: 3600,
  attempts: 14,
  lastError: 'The bank has not confirmed the refund',
  deadlineId: null,
}

const remittances = {
  'GET /api/remittance/remittance/reviews': { body: [] },
  'GET /api/payment/payment/reviews': { body: [] },
  'GET /api/membership/memberships/pending-accounts': { body: [] },
}

describe('reviews', () => {
  test('lists the top-ups that need review with what the bank last said', async () => {
    fakeRoutes({ ...signedInAs('VIEWER'), ...remittances, [listRoute]: { body: [review] } })
    renderApp('/reviews')

    const row = within(await screen.findByRole('row', { name: /r-1/ }))
    expect(row.getByRole('link', { name: '7' })).toHaveAttribute('href', '/members/7')
    expect(row.getByText('₩700')).toBeInTheDocument()
    expect(row.getByText('14 times')).toBeInTheDocument()
    expect(row.getByText('The bank has not confirmed the refund')).toBeInTheDocument()
  })

  test('names a top-up whose charge the bank refused although the money moved', async () => {
    const refused = { ...review, state: 'CHARGE_REFUSED_BUT_MOVED', attempts: 0, lastError: 'CHARGE_REFUSED_BUT_MOVED' }
    fakeRoutes({ ...signedInAs('VIEWER'), ...remittances, [listRoute]: { body: [refused] } })
    renderApp('/reviews')

    const row = within(await screen.findByRole('row', { name: /r-1/ }))
    expect(row.getByText('Charge refused, money moved')).toBeInTheDocument()
  })

  test('says when nothing needs review', async () => {
    fakeRoutes({ ...signedInAs(), ...remittances, [listRoute]: { body: [] } })
    renderApp('/reviews')

    expect(await screen.findByText('Nothing needs review.')).toBeInTheDocument()
  })

  test('a viewer gets no action', async () => {
    fakeRoutes({ ...signedInAs('VIEWER'), ...remittances, [listRoute]: { body: [review] } })
    renderApp('/reviews')

    await screen.findByRole('row', { name: /r-1/ })
    expect(screen.queryByRole('button', { name: 'Ask the bank again' })).not.toBeInTheDocument()
    expect(screen.queryByRole('columnheader', { name: 'Action' })).not.toBeInTheDocument()
  })

  test('an action waits for a reason and sends it', async () => {
    const received = fakeRoutes({
      ...signedInAs('OPERATOR'),
      ...remittances,
      [listRoute]: { body: [review] },
      [resolveRoute]: { body: { requestId: 'r-1', outcome: 'CHARGED' } },
    })
    renderApp('/reviews')
    const user = userEvent.setup()

    const resolve = await screen.findByRole('button', { name: 'Resolve as charged' })
    expect(resolve).toBeDisabled()
    await user.type(screen.getByLabelText('Reason for r-1'), ' The bank kept the charge ')
    await user.selectOptions(screen.getByLabelText('Reason code for r-1'), 'CONFIRMED_WITH_THE_OTHER_SIDE')
    await user.type(screen.getByLabelText('Reference for r-1'), ' CASE-7 ')
    await user.click(resolve)

    expect(await screen.findByRole('status')).toHaveTextContent('The wallet got the amount')
    const sent = received.find((request) => `${request.method} ${request.url}` === resolveRoute)
    expect(jsonBody(sent)).toEqual({
      outcome: 'CHARGED',
      reason: 'The bank kept the charge',
      reasonCode: 'CONFIRMED_WITH_THE_OTHER_SIDE',
      reference: 'CASE-7',
    })
  })

  test('asking the bank again shows what it answered', async () => {
    const received = fakeRoutes({
      ...signedInAs('ADMIN'),
      ...remittances,
      [listRoute]: { body: [review] },
      [askRoute]: { body: { requestId: 'r-1', outcome: 'UNCONFIRMED' } },
    })
    renderApp('/reviews')
    const user = userEvent.setup()

    await user.type(await screen.findByLabelText('Reason for r-1'), 'The bank is back')
    await user.click(screen.getByRole('button', { name: 'Ask the bank again' }))

    expect(await screen.findByRole('status')).toHaveTextContent('The bank has not confirmed the refund yet.')
    const sent = received.find((request) => `${request.method} ${request.url}` === askRoute)
    expect(jsonBody(sent)).toEqual({ reason: 'The bank is back', reasonCode: 'SYSTEM_FAULT' })
  })

  test('a top-up whose deadline failed is listed with that state and points at the deadline instead of the bank', async () => {
    const failed = { ...review, state: 'DEADLINE_FAILED', attempts: 10, lastError: 'The money store failed', deadlineId: 'd-2' }
    fakeRoutes({ ...signedInAs('OPERATOR'), ...remittances, [listRoute]: { body: [failed] } })
    renderApp('/reviews')

    const row = within(await screen.findByRole('row', { name: /r-1/ }))
    expect(row.getByText('Deadline failed')).toBeInTheDocument()
    expect(row.getByText('The money store failed')).toBeInTheDocument()
    expect(row.getByText(/Run its deadline again under Late deadlines/)).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Ask the bank again' })).not.toBeInTheDocument()
  })
})
