import { fakeRoutes, jsonBody } from '@jaypay/api/testing'
import { screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, test } from 'vitest'
import { region, renderApp, signedInAs } from '../test/render'

function queued<T>(reviews: T[]) {
  return { reviews, nextAfter: null, total: reviews.length }
}

const listRoute = 'GET /api/money/money/reviews?size=50'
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

const directRoute = 'GET /api/money/ledger/clearing/direct-top-ups?size=50'
const settleRoute = 'POST /api/money/ledger/clearing/direct-top-ups/t-9/settle'

const directTopUp = {
  requestId: 't-9',
  membershipId: '7',
  amount: 900,
  openedAt: '2026-12-06T01:00:00.000Z',
  ageSeconds: 7200,
}

const remittances = {
  [directRoute]: { body: { directTopUps: [], nextAfter: null, total: 0 } },
  'GET /api/remittance/remittance/reviews?size=50': { body: queued([]) },
  'GET /api/payment/payment/reviews?size=50': { body: queued([]) },
  'GET /api/membership/memberships/pending-accounts?size=50': { body: { pendingAccounts: [], nextAfter: null, total: 0 } },
}

describe('reviews', () => {
  test('lists the top-ups that need review with what the bank last said', async () => {
    fakeRoutes({ ...signedInAs('VIEWER'), ...remittances, [listRoute]: { body: queued([review]) } })
    renderApp('/reviews')

    const row = within(await (await region('Top-ups')).findByRole('row', { name: /r-1/ }))
    expect(row.getByRole('link', { name: '7' })).toHaveAttribute('href', '/members/7')
    expect(row.getByText('₩700')).toBeInTheDocument()
    expect(row.getByText('14 times')).toBeInTheDocument()
    expect(row.getByText('The bank has not confirmed the refund')).toBeInTheDocument()
  })

  test('names a top-up whose charge the bank refused although the money moved', async () => {
    const refused = { ...review, state: 'CHARGE_REFUSED_BUT_MOVED', attempts: 0, lastError: 'CHARGE_REFUSED_BUT_MOVED' }
    fakeRoutes({ ...signedInAs('VIEWER'), ...remittances, [listRoute]: { body: queued([refused]) } })
    renderApp('/reviews')

    const row = within(await (await region('Top-ups')).findByRole('row', { name: /r-1/ }))
    expect(row.getByText('Charge refused, money moved')).toBeInTheDocument()
  })

  test('says when nothing needs review', async () => {
    fakeRoutes({ ...signedInAs(), ...remittances, [listRoute]: { body: queued([]) } })
    renderApp('/reviews')

    expect(await screen.findByText('Nothing needs review.')).toBeInTheDocument()
  })

  test('a viewer gets no action', async () => {
    fakeRoutes({ ...signedInAs('VIEWER'), ...remittances, [listRoute]: { body: queued([review]) } })
    renderApp('/reviews')

    await (await region('Top-ups')).findByRole('row', { name: /r-1/ })
    expect(screen.queryByRole('button', { name: 'Ask the bank again' })).not.toBeInTheDocument()
    expect(screen.queryByRole('columnheader', { name: 'Action' })).not.toBeInTheDocument()
  })

  test('an action waits for a reason and sends it', async () => {
    const received = fakeRoutes({
      ...signedInAs('OPERATOR'),
      ...remittances,
      [listRoute]: { body: queued([review]) },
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
      [listRoute]: { body: queued([review]) },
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

  test('lists a direct top-up that is open and settles it with evidence', async () => {
    const received = fakeRoutes({
      ...signedInAs('OPERATOR'),
      ...remittances,
      [listRoute]: { body: queued([]) },
      [directRoute]: { body: { directTopUps: [directTopUp], nextAfter: null, total: 1 } },
      [settleRoute]: { body: { requestId: 't-9', outcome: 'RECEIVED_BY_THE_BANK', amount: 900 } },
    })
    renderApp('/reviews')
    const user = userEvent.setup()

    const row = within(await (await region('Direct top-ups')).findByRole('row', { name: /t-9/ }))
    expect(row.getByText('₩900')).toBeInTheDocument()
    expect(row.getByText('Late')).toBeInTheDocument()
    const settle = screen.getByRole('button', { name: 'Settle as received by the bank' })
    await user.type(screen.getByLabelText('Reason for t-9'), 'The statement shows the deposit')
    expect(settle).toBeDisabled()
    await user.type(screen.getByLabelText('Evidence for t-9'), ' statement line 4 ')
    await user.click(settle)

    expect(await screen.findByRole('status')).toHaveTextContent('The ledger counts the amount in the bank account')
    const sent = received.find((request) => `${request.method} ${request.url}` === settleRoute)
    expect(jsonBody(sent)).toEqual({
      outcome: 'RECEIVED_BY_THE_BANK',
      reason: 'The statement shows the deposit',
      reasonCode: 'CONFIRMED_WITH_THE_OTHER_SIDE',
      reference: 'statement line 4',
    })
  })

  test('a viewer sees an open direct top-up without an action', async () => {
    fakeRoutes({ ...signedInAs('VIEWER'), ...remittances, [listRoute]: { body: queued([]) }, [directRoute]: { body: { directTopUps: [directTopUp], nextAfter: null, total: 1 } } })
    renderApp('/reviews')

    await (await region('Direct top-ups')).findByRole('row', { name: /t-9/ })
    expect(screen.queryByRole('button', { name: 'Write off' })).not.toBeInTheDocument()
  })

  test('a top-up whose deadline failed is listed with that state and points at the deadline instead of the bank', async () => {
    const failed = { ...review, state: 'DEADLINE_FAILED', attempts: 10, lastError: 'The money store failed', deadlineId: 'd-2' }
    fakeRoutes({ ...signedInAs('OPERATOR'), ...remittances, [listRoute]: { body: queued([failed]) } })
    renderApp('/reviews')

    const row = within(await (await region('Top-ups')).findByRole('row', { name: /r-1/ }))
    expect(row.getByText('Deadline failed')).toBeInTheDocument()
    expect(row.getByText('The money store failed')).toBeInTheDocument()
    expect(row.getByText(/Run its deadline again under Late deadlines/)).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Ask the bank again' })).not.toBeInTheDocument()
  })

  test('pages the top-ups oldest first after the mark of the page before and back to the oldest', async () => {
    const mark = '1764982800000000.r-1'
    fakeRoutes({
      ...signedInAs('VIEWER'),
      ...remittances,
      [listRoute]: { body: { reviews: [review], nextAfter: mark, total: 2 } },
      [`${listRoute}&after=${encodeURIComponent(mark)}`]: {
        body: { reviews: [{ ...review, requestId: 'r-2' }], nextAfter: null, total: 2 },
      },
    })
    renderApp('/reviews')
    const user = userEvent.setup()

    const topUps = within(await screen.findByRole('region', { name: 'Top-ups' }))
    expect(await topUps.findByRole('row', { name: /r-1/ })).toBeInTheDocument()
    expect(topUps.getByText('2 top-ups wait for review, the oldest first.')).toBeInTheDocument()
    const pages = topUps.getByRole('navigation', { name: 'Pages of the top-ups to review' })
    await user.click(within(pages).getByRole('button', { name: 'Next' }))
    expect(await topUps.findByRole('row', { name: /r-2/ })).toBeInTheDocument()
    expect(topUps.queryByRole('row', { name: /r-1/ })).not.toBeInTheDocument()
    await user.click(within(pages).getByRole('button', { name: 'Oldest' }))
    expect(await topUps.findByRole('row', { name: /r-1/ })).toBeInTheDocument()
  })

  test('the open direct top-ups page oldest first with a mark and say how many are open', async () => {
    fakeRoutes({
      ...signedInAs('VIEWER'),
      ...remittances,
      [listRoute]: { body: queued([]) },
      [directRoute]: { body: { directTopUps: [directTopUp], nextAfter: 'mark-1', total: 2 } },
      [`${directRoute}&after=mark-1`]: {
        body: { directTopUps: [{ ...directTopUp, requestId: 't-10' }], nextAfter: null, total: 2 },
      },
    })
    renderApp('/reviews')
    const user = userEvent.setup()

    const direct = await region('Direct top-ups')
    expect(await direct.findByText('2 open direct top-ups, the oldest first.')).toBeInTheDocument()
    await user.click(
      within(direct.getByRole('navigation', { name: 'Pages of the direct top-ups' })).getByRole('button', { name: 'Next' }),
    )
    expect(await direct.findByRole('row', { name: /t-10/ })).toBeInTheDocument()
    expect(direct.queryByRole('row', { name: /t-9/ })).not.toBeInTheDocument()
  })
})
