import { fakeRoutes } from '@jaypay/api/testing'
import { chooseTimeZone } from '@jaypay/ui/timeZone'
import { screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, test } from 'vitest'
import { renderApp, signedInAs } from '../test/render'

const recordRoute = 'GET /api/payment/settlement/exports?size=50'

const exported = {
  exportId: 12,
  staff: 'dana',
  role: 'settlement-operator',
  groups: 'finance,risk',
  view: 'payouts',
  list: 'payouts',
  filter: 'status=NEEDS_REVIEW',
  format: 'CSV',
  memberIds: 'MASKED',
  outcome: 'EXPORTED',
  rows: 1234,
  fileName: 'payouts-status-NEEDS_REVIEW-20261207T101503Z.csv',
  exportedAt: '2026-12-07T10:15:03.000Z',
}
const refused = { ...exported, exportId: 13, staff: 'lee', role: 'settlement-manager', memberIds: 'WHOLE', outcome: 'TOO_MANY_ROWS', rows: 50002, fileName: null, filter: '' }

afterEach(() => {
  chooseTimeZone('UTC')
})

describe('the export record of the settlement site', () => {
  test('is shown in UTC, and in the time zone a person chooses', async () => {
    fakeRoutes({
      ...signedInAs('settlement-manager', ['risk']),
      [recordRoute]: { body: { exports: [exported], nextBefore: null } },
    })
    renderApp('/exports')

    expect(await screen.findByText(/^Dec 7, 2026, 10:15\sAM UTC$/)).toBeInTheDocument()
    await userEvent.selectOptions(screen.getByLabelText('Times in'), 'Pacific/Auckland')
    expect(screen.getByText(/^Dec 7, 2026, 11:15\sPM Pacific\/Auckland$/)).toBeInTheDocument()
  })

  test('a settlement manager reads who exported which list with which filter and how many rows', async () => {
    fakeRoutes({
      ...signedInAs('settlement-manager', ['risk']),
      [recordRoute]: { body: { exports: [refused, exported], nextBefore: null } },
    })
    renderApp('/exports')

    const row = within(await screen.findByRole('row', { name: /dana/ }))
    expect(row.getByText('payouts of payouts')).toBeInTheDocument()
    expect(row.getByText('status=NEEDS_REVIEW')).toBeInTheDocument()
    expect(row.getByText('1,234')).toBeInTheDocument()
    expect(row.getByText('Masked')).toBeInTheDocument()
    expect(row.getByText('Exported')).toBeInTheDocument()
    expect(row.getByText(/payouts-status-NEEDS_REVIEW-20261207T101503Z\.csv/)).toBeInTheDocument()
    const other = within(screen.getByRole('row', { name: /lee/ }))
    expect(other.getByText('Refused, too many rows')).toBeInTheDocument()
    expect(other.getByText('50,002')).toBeInTheDocument()
    expect(other.getByText('Whole')).toBeInTheDocument()
    expect(other.getByText('None')).toBeInTheDocument()
  })

  test('pages the export record from a cursor kept in the address', async () => {
    fakeRoutes({
      ...signedInAs('settlement-manager', ['risk']),
      [recordRoute]: { body: { exports: [exported], nextBefore: 12 } },
      [`${recordRoute}&before=12`]: { body: { exports: [refused], nextBefore: null } },
    })
    renderApp('/exports')
    const user = userEvent.setup()

    await screen.findByRole('row', { name: /dana/ })
    await user.click(within(screen.getByRole('navigation', { name: 'Pages' })).getByRole('button', { name: 'Older' }))
    expect(await screen.findByRole('row', { name: /lee/ })).toBeInTheDocument()
    expect(screen.getByText('Page 2')).toBeInTheDocument()
    expect(screen.queryByRole('row', { name: /dana/ })).not.toBeInTheDocument()
  })

  test('a settlement operator has no export record to open', async () => {
    const received = fakeRoutes({ ...signedInAs('settlement-operator', ['risk']) })
    renderApp('/exports')

    expect(await screen.findByRole('navigation')).toBeInTheDocument()
    expect(screen.queryByRole('link', { name: 'Export record' })).not.toBeInTheDocument()
    expect(screen.queryByRole('heading', { name: 'Export record' })).not.toBeInTheDocument()
    expect(received.map((request) => request.url)).not.toContain('/api/payment/settlement/exports?size=50')
  })
})
