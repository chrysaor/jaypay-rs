import { fakeRoutes } from '@jaypay/api/testing'
import { screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, beforeEach, describe, expect, test, vi } from 'vitest'
import { renderApp, signedInAs } from './test/render'

const reviewList = 'GET /api/payment/settlement/payouts?status=NEEDS_REVIEW&size=50'
const unconfirmedList = 'GET /api/payment/settlement/payouts?status=UNCONFIRMED&size=50'
const reviewExport = 'GET /api/payment/settlement/payouts/export?status=NEEDS_REVIEW'
const unconfirmedExport = 'GET /api/payment/settlement/payouts/export?status=UNCONFIRMED'
const fileName = 'payouts-status-NEEDS_REVIEW-20261207T101503Z.csv'

const saved: Blob[] = []
const clicked: string[] = []

beforeEach(() => {
  saved.length = 0
  clicked.length = 0
  vi.stubGlobal(
    'URL',
    Object.assign(URL, {
      createObjectURL: (blob: Blob) => {
        saved.push(blob)
        return 'blob:export'
      },
      revokeObjectURL: () => undefined,
    }),
  )
  vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(function (this: HTMLAnchorElement) {
    clicked.push(this.download)
  })
})

afterEach(() => {
  vi.restoreAllMocks()
})

describe('the export menu of a list', () => {
  test('downloads the rows of the filter of the screen under the name the server gives', async () => {
    const received = fakeRoutes({
      ...signedInAs('settlement-operator', ['finance']),
      [unconfirmedList]: { body: { payouts: [], nextBefore: null } },
      [reviewList]: { body: { payouts: [], nextBefore: null } },
      [reviewExport]: {
        text: '﻿payoutId,merchantId\r\n5,10••••42\r\n',
        headers: { 'Content-Type': 'text/csv; charset=utf-8', 'Content-Disposition': `attachment; filename="${fileName}"` },
      },
    })
    renderApp('/payouts?status=NEEDS_REVIEW')
    const user = userEvent.setup()

    await user.click(await screen.findByRole('button', { name: 'Download the payouts of this status as CSV' }))

    expect(await screen.findByRole('status')).toHaveTextContent(`Downloaded ${fileName}.`)
    expect(clicked).toEqual([fileName])
    expect(await saved[0]?.text()).toContain('5,10••••42')
    expect(received.map((request) => `${request.method} ${request.url}`)).toContain(reviewExport)
  })

  test('says how many rows a download holds and that it is recorded, and shows the email choice as not built', async () => {
    fakeRoutes({ ...signedInAs('settlement-operator', ['finance']), [unconfirmedList]: { body: { payouts: [], nextBefore: null } } })
    renderApp('/payouts')

    expect(await screen.findByText(/A download holds up to 50,000 rows/)).toBeInTheDocument()
    expect(screen.getByText(/Every export is recorded with your name/)).toBeInTheDocument()
    expect(screen.getByRole('button', { name: 'Email me the file of the payouts of this status' })).toBeDisabled()
  })

  test('shows the count and the hint when the server refuses an export above the limit, and saves nothing', async () => {
    fakeRoutes({
      ...signedInAs('settlement-operator', ['finance']),
      [unconfirmedList]: { body: { payouts: [], nextBefore: null } },
      [unconfirmedExport]: {
        status: 400,
        body: {
          error: 'EXPORT_TOO_LARGE',
          message: 'The filter selects 50002 rows and an export holds at most 50000. Narrow the filter and export again.',
          rows: 50002,
          limit: 50000,
        },
      },
    })
    renderApp('/payouts')
    const user = userEvent.setup()

    await user.click(await screen.findByRole('button', { name: 'Download the payouts of this status as CSV' }))

    expect(await screen.findByRole('alert')).toHaveTextContent('The filter selects 50002 rows')
    expect(saved).toEqual([])
    expect(screen.queryByRole('status')).not.toBeInTheDocument()
  })
})
