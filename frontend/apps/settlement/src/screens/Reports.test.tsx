import { fakeRoutes } from '@jaypay/api/testing'
import { screen, within } from '@testing-library/react'
import { describe, expect, test } from 'vitest'
import { renderApp, signedInAs } from '../test/render'

const copiesRoute = 'GET /api/payment/settlement/reports/copies'
const salesRoute = 'GET /api/payment/settlement/reports/sales'
const timesRoute = 'GET /api/payment/settlement/reports/settlement-times'
const payablesRoute = 'GET /api/payment/settlement/reports/payables'
const failedRoute = 'GET /api/payment/settlement/reports/failed-payments'
const domainRoute = 'GET /api/payment/settlement/reports/by-domain'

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
  copy('payout_batch'),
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
  [domainRoute]: report(
    [copy('ledger_entry'), copy('ledger_line')],
    [
      { day: '2026-12-06', domain: 'PAYMENT', entries: 3, amount: 30000 },
      { day: '2026-12-06', domain: 'BANK', entries: 1, amount: 970 },
    ],
  ),
}

function sales(count: number) {
  return Array.from({ length: count }, (_, index) => ({
    ...sale,
    merchantId: String(1009001 + index),
  }))
}

describe('reports of the settlement site', () => {
  test('each report says as of when its copies are and shows its numbers, one report at a time', async () => {
    const received = fakeRoutes({
      ...signedInAs('settlement-manager', ['finance']),
      ...answered,
    })
    const user = renderApp('/reports')

    const sales = within(await screen.findByRole('region', { name: 'Sales, fees and payouts' }))
    expect(await sales.findByRole('status')).toHaveTextContent(
      'As of Dec 7, 2026, 5:00 AM UTC, under a minute ago, read from the copies payment and payout.',
    )
    const row = within(sales.getByRole('row', { name: /2026-12-06 1009001/ }))
    expect(row.getByText('₩30,000')).toBeInTheDocument()
    expect(row.getByText('₩19,400')).toBeInTheDocument()

    const copies = within(screen.getByRole('region', { name: 'Copies' }))
    expect(
      await copies.findByRole('row', {
        name: /ledger_line Current Dec 7, 2026, 5:00\sAM UTC under a minute 1.5 s None/,
      }),
    ).toBeInTheDocument()
    expect(copies.getByRole('row', { name: /payout Current .* under a minute Unknown None/ })).toBeInTheDocument()
    expect(copies.getByText(/A copy older than 3 min is behind/)).toBeInTheDocument()
    expect(received.some((request) => request.url.includes('/reports/payables'))).toBe(false)

    await user.click(screen.getByRole('button', { name: 'Payables over time' }))
    const payables = within(await screen.findByRole('region', { name: 'Payables over time' }))
    expect(await payables.findByRole('row', { name: /2026-12-06 -₩500 ₩28,600/ })).toBeInTheDocument()
    expect(screen.queryByRole('region', { name: 'Sales, fees and payouts' })).not.toBeInTheDocument()

    await user.click(screen.getByRole('button', { name: 'Time from payment to settlement' }))
    const times = within(await screen.findByRole('region', { name: 'Time from payment to settlement' }))
    expect(
      await times.findByRole('row', {
        name: /2026-12-06 2 1 h 2 min 1 h 4 min 1 h 5 min/,
      }),
    ).toBeInTheDocument()

    await user.click(screen.getByRole('button', { name: 'Failed payments' }))
    const failed = within(await screen.findByRole('region', { name: 'Failed payments' }))
    expect(await failed.findByRole('row', { name: /2026-12-06 1009001 1 4 ₩7,000/ })).toBeInTheDocument()
  })

  test('the ledger by domain names each domain in words and narrows to one', async () => {
    const received = fakeRoutes({
      ...signedInAs('settlement-viewer', ['risk']),
      ...answered,
      [`${domainRoute}?domain=PAYMENT`]: report(
        [copy('ledger_entry'), copy('ledger_line')],
        [{ day: '2026-12-06', domain: 'PAYMENT', entries: 3, amount: 30000 }],
      ),
    })
    const user = renderApp('/reports?report=by-domain')

    const byDomain = within(await screen.findByRole('region', { name: 'Ledger by domain' }))
    expect(await byDomain.findByRole('row', { name: /2026-12-06 Payments 3 ₩30,000/ })).toBeInTheDocument()
    expect(byDomain.getByRole('row', { name: /2026-12-06 Answers of the bank 1 ₩970/ })).toBeInTheDocument()
    expect(screen.queryByLabelText('Merchant id')).not.toBeInTheDocument()

    await user.selectOptions(screen.getByLabelText('Domain'), 'PAYMENT')
    await user.click(screen.getByRole('button', { name: 'Show' }))

    await expect
      .poll(() => received.map((request) => request.url))
      .toContain('/api/payment/settlement/reports/by-domain?domain=PAYMENT')
    expect(await screen.findByLabelText('Domain')).toHaveValue('PAYMENT')
    await expect.poll(() => screen.queryByRole('row', { name: /Answers of the bank/ })).toBeNull()
  })

  test('a long report shows 20 rows a page, keeps the page in the address and starts again on new days', async () => {
    const received = fakeRoutes({
      ...signedInAs('settlement-manager', ['finance']),
      ...answered,
      [salesRoute]: report([copy('payment'), copy('payout')], sales(45)),
      [`${salesRoute}?from=2026-12-01`]: report([copy('payment'), copy('payout')], sales(25)),
    })
    const user = renderApp('/reports?page=2')

    expect(await screen.findByText('Rows 21–40 of 45')).toBeInTheDocument()
    expect(screen.getByRole('row', { name: /1009021/ })).toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: 'Last' }))
    expect(await screen.findByText('Rows 41–45 of 45')).toBeInTheDocument()

    await user.type(screen.getByLabelText('From'), '2026-12-01')
    await user.click(screen.getByRole('button', { name: 'Show' }))

    expect(await screen.findByText('Rows 1–20 of 25')).toBeInTheDocument()
    expect(received.at(-1)?.url).toBe('/api/payment/settlement/reports/sales?from=2026-12-01')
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
    expect(status).toHaveTextContent('As of Dec 7, 2026, 2:55 AM UTC, 2 h 5 min ago')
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

  test('the days and the merchant asked for stay with the reports that take them, and a report without its copy shows the answer', async () => {
    const received = fakeRoutes({
      ...signedInAs('settlement-operator', ['merchant-operations']),
      ...answered,
      [`${payablesRoute}?from=2026-12-01&to=2026-12-07&merchantId=1009001`]: {
        status: 503,
        body: {
          error: 'COPY_NOT_READY',
          message: 'ClickHouse has not copied ledger_line from PostgreSQL yet.',
        },
      },
    })
    const user = renderApp('/reports?report=failed-payments')

    await screen.findByRole('region', { name: 'Failed payments' })
    await user.type(screen.getByLabelText('From'), '2026-12-01')
    await user.type(screen.getByLabelText('To'), '2026-12-07')
    await user.type(screen.getByLabelText('Merchant id'), '1009001')
    await user.click(screen.getByRole('button', { name: 'Show' }))

    const asked = () => received.map((request) => `${request.method} ${request.url}`)
    await expect.poll(asked).toContain(`${failedRoute}?from=2026-12-01&to=2026-12-07&merchantId=1009001`)

    await user.click(screen.getByRole('button', { name: 'Time from payment to settlement' }))
    await expect.poll(asked).toContain(`${timesRoute}?from=2026-12-01&to=2026-12-07`)

    await user.click(screen.getByRole('button', { name: 'Payables over time' }))
    const payables = within(await screen.findByRole('region', { name: 'Payables over time' }))
    expect(await payables.findByRole('alert')).toHaveTextContent(
      'ClickHouse has not copied ledger_line from PostgreSQL yet.',
    )
    expect(asked()).toContain(`${payablesRoute}?from=2026-12-01&to=2026-12-07&merchantId=1009001`)
  })
})
