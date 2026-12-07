import { fakeRoutes } from '@jaypay/api/testing'
import { screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, test } from 'vitest'
import { renderApp, signedInAs } from '../test/render'

const copiesRoute = 'GET /api/payment/settlement/reports/copies'
const salesRoute = 'GET /api/payment/settlement/reports/sales'
const timesRoute = 'GET /api/payment/settlement/reports/settlement-times'
const payablesRoute = 'GET /api/payment/settlement/reports/payables'
const failedRoute = 'GET /api/payment/settlement/reports/failed-payments'

function copy(name: string, more: object = {}) {
  return {
    copy: name,
    state: 'CURRENT',
    copiedAt: '2026-12-07T05:00:00Z',
    ageSeconds: 40,
    lastTriedAt: '2026-12-07T05:00:00Z',
    nextTryAt: '2026-12-07T05:01:00Z',
    failure: null,
    tookMilliseconds: 1500,
    ...more,
  }
}

function report(copies: object[], rows: object[], more: object = {}) {
  return {
    body: {
      copiedAt: '2026-12-07T05:00:00Z',
      ageSeconds: 40,
      state: 'CURRENT',
      copies,
      from: '2026-11-08',
      to: '2026-12-07',
      truncated: false,
      rows,
      ...more,
    },
  }
}

const everyCopy = [
  ...['ledger_entry', 'ledger_line', 'payment'].map((name) => copy(name)),
  copy('payout', { tookMilliseconds: null }),
]
const sale = {
  merchantId: '1009001',
  day: '2026-12-06',
  payments: 3,
  sales: 30000,
  fees: 900,
  refunded: 1000,
  feesGivenBack: 30,
  payouts: 2,
  paidOut: 19400,
}

const answered = {
  [copiesRoute]: {
    body: {
      copiedEverySeconds: 60,
      behindAfterSeconds: 180,
      copies: everyCopy,
    },
  },
  [salesRoute]: report([copy('payment'), copy('payout')], [sale]),
  [timesRoute]: report(
    [copy('payment')],
    [
      {
        day: '2026-12-06',
        payments: 2,
        totalSeconds: 7500,
        medianSeconds: 3750,
        p95Seconds: 3885.5,
        longestSeconds: 3900,
      },
    ],
  ),
  [payablesRoute]: report(
    [copy('ledger_entry'), copy('ledger_line')],
    [{ day: '2026-12-06', change: -500, balance: 28600 }],
  ),
  [failedRoute]: report(
    [copy('payment')],
    [
      {
        merchantId: '1009001',
        day: '2026-12-06',
        payments: 4,
        failed: 1,
        failedAmount: 7000,
      },
    ],
  ),
}

describe('reports of the settlement site', () => {
  test('each report says as of when its copies are and shows its numbers', async () => {
    fakeRoutes({
      ...signedInAs('settlement-manager', ['finance']),
      ...answered,
    })
    renderApp('/reports')

    const sales = within(await screen.findByRole('region', { name: 'Sales, fees and payouts' }))
    expect(await sales.findByRole('status')).toHaveTextContent(
      'As of 2026-12-07 05:00:00 UTC, under a minute ago, read from the copies payment and payout.',
    )
    const row = within(sales.getByRole('row', { name: /2026-12-06 1009001/ }))
    expect(row.getByText('₩30,000')).toBeInTheDocument()
    expect(row.getByText('₩19,400')).toBeInTheDocument()

    const copies = within(screen.getByRole('region', { name: 'Copies' }))
    expect(
      await copies.findByRole('row', {
        name: /ledger_line Current 2026-12-07 05:00:00 UTC under a minute 1.5 s None/,
      }),
    ).toBeInTheDocument()
    expect(copies.getByRole('row', { name: /payout Current .* under a minute Unknown None/ })).toBeInTheDocument()
    expect(copies.getByText(/A copy older than 3 min is behind/)).toBeInTheDocument()

    const payables = within(screen.getByRole('region', { name: 'Payables over time' }))
    expect(await payables.findByRole('row', { name: /2026-12-06 -₩500 ₩28,600/ })).toBeInTheDocument()
    const times = within(screen.getByRole('region', { name: 'Time from payment to settlement' }))
    expect(
      await times.findByRole('row', {
        name: /2026-12-06 2 1 h 2 min 1 h 4 min 1 h 5 min/,
      }),
    ).toBeInTheDocument()
    const failed = within(screen.getByRole('region', { name: 'Failed payments' }))
    expect(await failed.findByRole('row', { name: /2026-12-06 1009001 1 4 ₩7,000/ })).toBeInTheDocument()
  })

  test('a report whose copy is behind says so with the failure, and a viewer sees masked merchants', async () => {
    const behind = copy('payment', {
      state: 'BEHIND',
      ageSeconds: 7500,
      failure: 'column fee does not exist',
      tookMilliseconds: 24500,
      copiedAt: '2026-12-07T02:55:00Z',
    })
    fakeRoutes({
      ...signedInAs('settlement-viewer', ['risk']),
      ...answered,
      [copiesRoute]: {
        body: {
          copiedEverySeconds: 60,
          behindAfterSeconds: 180,
          copies: [behind],
        },
      },
      [salesRoute]: report([copy('payout'), behind], [{ ...sale, merchantId: '10••••01' }], {
        copiedAt: '2026-12-07T02:55:00Z',
        state: 'BEHIND',
        ageSeconds: 7500,
        truncated: true,
      }),
    })
    renderApp('/reports')

    const sales = within(await screen.findByRole('region', { name: 'Sales, fees and payouts' }))
    const status = await sales.findByRole('status')
    expect(status).toHaveTextContent('As of 2026-12-07 02:55:00 UTC, 2 h 5 min ago')
    expect(status).toHaveTextContent('The copy is behind, so newer payments are missing.')
    expect(status).toHaveTextContent('The last copy of payment failed.')
    expect(status).toHaveTextContent('Only the newest 1000 rows are shown.')
    expect(sales.getByText('10••••01')).toBeInTheDocument()
    const copies = within(screen.getByRole('region', { name: 'Copies' }))
    expect(
      await copies.findByRole('row', {
        name: /payment Behind .* 2 h 5 min 24.5 s column fee does not exist/,
      }),
    ).toBeInTheDocument()
  })

  test('the days and the merchant asked for go to every report, and a report without its copy shows the answer', async () => {
    const received = fakeRoutes({
      ...signedInAs('settlement-operator', ['merchant-operations']),
      ...answered,
      [payablesRoute]: {
        status: 503,
        body: {
          error: 'COPY_NOT_READY',
          message: 'ClickHouse has not copied ledger_line from PostgreSQL yet.',
        },
      },
    })
    renderApp('/reports')
    const user = userEvent.setup()

    const payables = within(await screen.findByRole('region', { name: 'Payables over time' }))
    expect(await payables.findByRole('alert')).toHaveTextContent(
      'ClickHouse has not copied ledger_line from PostgreSQL yet.',
    )

    await user.type(screen.getByLabelText('From'), '2026-12-01')
    await user.type(screen.getByLabelText('To'), '2026-12-07')
    await user.type(screen.getByLabelText('Merchant id'), '1009001')
    await user.click(screen.getByRole('button', { name: 'Show' }))

    await screen.findByRole('region', { name: 'Failed payments' })
    const asked = () => received.map((request) => `${request.method} ${request.url}`)
    await expect.poll(asked).toContain(`${failedRoute}?from=2026-12-01&to=2026-12-07&merchantId=1009001`)
    expect(asked()).toContain(`${salesRoute}?from=2026-12-01&to=2026-12-07&merchantId=1009001`)
    expect(asked()).toContain(`${timesRoute}?from=2026-12-01&to=2026-12-07`)
  })
})
