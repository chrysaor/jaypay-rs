import { fakeRoutes, jsonBody } from '@jaypay/api/testing'
import { screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, test } from 'vitest'
import { renderApp, signedInAs } from '../test/render'

const topUps = { 'GET /api/money/money/reviews': { body: [] }, 'GET /api/payment/payment/reviews': { body: [] } }
const listRoute = 'GET /api/remittance/remittance/reviews'
const refundRoute = 'POST /api/remittance/remittance/reviews/id-1/refund'
const retryRoute = 'POST /api/remittance/remittance/reviews/id-1/retry'
const confirmRoute = 'POST /api/remittance/remittance/reviews/id-1/confirm-bank-mismatch'

const review = {
  remittanceId: 'id-1',
  requestId: 'rm-1',
  fromMembershipId: '7',
  amount: 2500,
  state: 'DEBITED',
  requestedAt: '2026-12-06T01:00:00.000Z',
  ageSeconds: 3600,
  attempts: 3,
  lastError: 'The sender is debited and the credit of the receiver is not confirmed',
  reviewReason: 'SWEEP_GAVE_UP',
  bankAnswer: null,
  bankAnsweredAt: null,
  bankProcessingSince: null,
  refusalCode: null,
  refusalMessage: null,
  bankAnswerMismatch: false,
}

const mismatch = {
  ...review,
  state: 'COMPLETED',
  lastError:
    'The bank refused the transfer although its money moved, so the remittance completed. Confirm it with the evidence from the bank',
  reviewReason: 'BANK_ANSWER_MISMATCH',
  bankAnswer: 'REFUSED_BUT_MOVED',
  bankAnsweredAt: '2026-12-06T02:00:00.000Z',
  refusalCode: 'ACCOUNT_CLOSED',
  refusalMessage: 'The account is closed',
  bankAnswerMismatch: true,
}

describe('remittance reviews', () => {
  test('lists the remittances the sweep gave up on with what they wait for', async () => {
    fakeRoutes({
      ...signedInAs('VIEWER'),
      ...topUps,
      [listRoute]: { body: [review] },
    })
    renderApp('/reviews')

    const row = within(await screen.findByRole('row', { name: /rm-1/ }))
    expect(row.getByRole('link', { name: '7' })).toHaveAttribute('href', '/members/7')
    expect(row.getByText('₩2,500')).toBeInTheDocument()
    expect(row.getByText('DEBITED')).toBeInTheDocument()
    expect(row.getByText(review.lastError)).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Refund the sender' })).not.toBeInTheDocument()
  })

  test('says when no remittance needs review', async () => {
    fakeRoutes({ ...signedInAs(), ...topUps, [listRoute]: { body: [] } })
    renderApp('/reviews')

    expect(await screen.findByText('No remittance needs review.')).toBeInTheDocument()
  })

  test('a refund waits for a reason and sends the reason code, the reason and the reference', async () => {
    const received = fakeRoutes({
      ...signedInAs('OPERATOR'),
      ...topUps,
      [listRoute]: { body: [review] },
      [refundRoute]: {
        body: { remittanceId: 'id-1', remittanceStatus: 'REFUNDED' },
      },
    })
    renderApp('/reviews')
    const user = userEvent.setup()

    const refund = await screen.findByRole('button', {
      name: 'Refund the sender',
    })
    expect(refund).toBeDisabled()
    await user.selectOptions(screen.getByLabelText('Reason code for rm-1'), 'CUSTOMER_REQUEST')
    await user.type(screen.getByLabelText('Reason for rm-1'), ' The receiver never got it ')
    await user.type(screen.getByLabelText('Reference for rm-1'), 'CASE-1')
    await user.click(refund)

    expect(await screen.findByRole('status')).toHaveTextContent('The remittance is now REFUNDED.')
    const sent = received.find((request) => `${request.method} ${request.url}` === refundRoute)
    expect(jsonBody(sent)).toEqual({
      reasonCode: 'CUSTOMER_REQUEST',
      reason: 'The receiver never got it',
      reference: 'CASE-1',
    })
  })

  test('a remittance whose debit is not confirmed is tried again and not refunded', async () => {
    const received = fakeRoutes({
      ...signedInAs('ADMIN'),
      ...topUps,
      [listRoute]: { body: [{ ...review, state: 'REQUESTED' }] },
      [retryRoute]: {
        body: { remittanceId: 'id-1', remittanceStatus: 'COMPLETED' },
      },
    })
    renderApp('/reviews')
    const user = userEvent.setup()

    await user.type(await screen.findByLabelText('Reason for rm-1'), 'money-service is back')
    expect(screen.getByRole('button', { name: 'Refund the sender' })).toBeDisabled()
    await user.click(screen.getByRole('button', { name: 'Try again' }))

    expect(await screen.findByRole('status')).toHaveTextContent('The remittance is now COMPLETED.')
    const sent = received.find((request) => `${request.method} ${request.url}` === retryRoute)
    expect(jsonBody(sent)).toEqual({
      reasonCode: 'SYSTEM_FAULT',
      reason: 'money-service is back',
    })
  })

  test('shows why a remittance is listed, what the bank answered and why it refused', async () => {
    fakeRoutes({
      ...signedInAs('VIEWER'),
      ...topUps,
      [listRoute]: {
        body: [
          { ...mismatch, remittanceId: 'id-2', requestId: 'rm-2' },
          {
            ...review,
            state: 'TRANSFERRING',
            reviewReason: 'BANK_STILL_PROCESSING',
            bankAnswer: 'STILL_PROCESSING',
            bankProcessingSince: '2026-12-06T01:00:00.000Z',
          },
        ],
      },
    })
    renderApp('/reviews')

    const refused = within(await screen.findByRole('row', { name: /rm-2/ }))
    expect(refused.getByText('The bank refused the transfer although its money moved')).toBeInTheDocument()
    expect(refused.getByText(/Bank answer: REFUSED_BUT_MOVED/)).toBeInTheDocument()
    expect(refused.getByText(/Refusal: ACCOUNT_CLOSED The account is closed/)).toBeInTheDocument()
    const processing = within(screen.getByRole('row', { name: /rm-1/ }))
    expect(processing.getByText('The bank still processes the transfer')).toBeInTheDocument()
    expect(processing.getByText(/Bank answer: STILL_PROCESSING/)).toBeInTheDocument()
    expect(processing.queryByText(/Refusal:/)).not.toBeInTheDocument()
  })

  test('a mismatch with the bank is only confirmed, and only with the reference of the evidence', async () => {
    const received = fakeRoutes({
      ...signedInAs('OPERATOR'),
      ...topUps,
      [listRoute]: { body: [mismatch] },
      [confirmRoute]: {
        body: { remittanceId: 'id-1', remittanceStatus: 'COMPLETED' },
      },
    })
    renderApp('/reviews')
    const user = userEvent.setup()

    const confirm = await screen.findByRole('button', { name: 'Confirm the bank mismatch' })
    expect(screen.queryByRole('button', { name: 'Refund the sender' })).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Try again' })).not.toBeInTheDocument()
    await user.selectOptions(screen.getByLabelText('Reason code for rm-1'), 'CONFIRMED_WITH_THE_OTHER_SIDE')
    await user.type(screen.getByLabelText('Reason for rm-1'), 'The bank statement shows the money left')
    expect(confirm).toBeDisabled()
    await user.type(screen.getByLabelText('Reference for rm-1'), 'STATEMENT-7')
    await user.click(confirm)

    expect(await screen.findByRole('status')).toHaveTextContent('The remittance is now COMPLETED.')
    const sent = received.find((request) => `${request.method} ${request.url}` === confirmRoute)
    expect(jsonBody(sent)).toEqual({
      reasonCode: 'CONFIRMED_WITH_THE_OTHER_SIDE',
      reason: 'The bank statement shows the money left',
      reference: 'STATEMENT-7',
    })
  })
})
