import { fakeRoutes } from '@jaypay/api/testing'
import { screen, within } from '@testing-library/react'
import { describe, expect, test, vi } from 'vitest'
import { renderApp, signedInAs, type TestRole } from '../test/render'

const listRoute = 'GET /api/payment/payment/normal-status'

const payment = {
  paymentId: 10,
  requestId: 'r-10',
  requestMembershipId: '1',
  franchiseId: '71',
  requestPrice: 12000,
  feeRateBasisPoints: 350,
  fee: 420,
  payout: 11580,
  paymentStatus: 'PAID',
  approvedAt: '2026-11-24T10:00:00.000+00:00',
}
const another = { ...payment, paymentId: 11, requestPrice: 8000, fee: 280, payout: 7720, franchiseId: '72' }
const third = { ...payment, paymentId: 12, requestMembershipId: '2' }

function many(count: number, franchiseId = '71') {
  return Array.from({ length: count }, (_, index) => ({ ...payment, paymentId: 100 + index, franchiseId }))
}

function paymentRows() {
  return screen.getAllByRole('row').slice(1)
}

function listed() {
  return paymentRows().map((row) => within(row).getAllByRole('cell')[0]?.textContent)
}

describe('settlement', () => {
  test('lists the payments awaiting payout with their total', async () => {
    fakeRoutes({ ...signedInAs(), [listRoute]: { body: [payment, another] } })
    renderApp('/settlement')

    const row = within(await screen.findByRole('row', { name: /#10/ }))
    expect(row.getByText('#10')).toBeInTheDocument()
    expect(row.getByText('₩12,000')).toBeInTheDocument()
    expect(row.getByText('3.5%')).toBeInTheDocument()
    expect(row.getByText('₩420')).toBeInTheDocument()
    expect(row.getByText('₩11,580')).toBeInTheDocument()
    expect(row.getByText('Awaiting payout')).toBeInTheDocument()
    expect(screen.getByText(/2 payments awaiting settlement/)).toHaveTextContent(
      '2 payments awaiting settlement, ₩20,000 in total, ₩19,300 to pay out',
    )
  })

  test('the paying member and the merchant open their member page', async () => {
    fakeRoutes({ ...signedInAs('VIEWER'), [listRoute]: { body: [payment] } })
    renderApp('/settlement')

    const row = within(await screen.findByRole('row', { name: /#10/ }))
    expect(row.getByRole('link', { name: '1' })).toHaveAttribute('href', '/members/1')
    expect(row.getByRole('link', { name: '71' })).toHaveAttribute('href', '/members/71')
  })

  test('says that the batch pays out and the bank confirmation clears the list', async () => {
    fakeRoutes({ ...signedInAs(), [listRoute]: { body: [payment] } })
    renderApp('/settlement')

    expect(
      await screen.findByText('The settlement batch pays each merchant. A payment leaves this list once the bank confirms its transfer.'),
    ).toBeInTheDocument()
  })

  test.each<TestRole>(['ADMIN', 'OPERATOR', 'VIEWER'])('%s can only read the queue', async (role) => {
    const requests = fakeRoutes({ ...signedInAs(role), [listRoute]: { body: [payment] } })
    renderApp('/settlement')

    const row = within(await screen.findByRole('row', { name: /#10/ }))
    expect(row.queryByRole('button')).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Mark settled' })).not.toBeInTheDocument()
    expect(requests.some((r) => r.url.endsWith('/finish-settlement'))).toBe(false)
  })

  test('an empty queue says nothing is waiting', async () => {
    fakeRoutes({ ...signedInAs(), [listRoute]: { body: [] } })
    renderApp('/settlement')

    expect(await screen.findByText('No payments are awaiting settlement.')).toBeInTheDocument()
  })

  test('a queue that cannot be loaded shows the error', async () => {
    fakeRoutes({ ...signedInAs(), [listRoute]: { status: 502 } })
    renderApp('/settlement')

    expect(await screen.findByRole('alert')).toHaveTextContent('HTTP 502')
  })

  test.each([
    ['the payment with its mark', '#11', ['#11']],
    ['the payment', '11', ['#11']],
    ['the paying member', '2', ['#12']],
    ['the merchant', '72', ['#11']],
  ])('a search link by %s lists only what it finds and keeps the totals of the whole queue', async (_, search, found) => {
    fakeRoutes({ ...signedInAs(), [listRoute]: { body: [payment, another, third] } })
    renderApp(`/settlement?q=${encodeURIComponent(search)}`)

    await screen.findByRole('table')
    expect(listed()).toEqual(found)
    expect(screen.getByLabelText('Payment, member or merchant ID')).toHaveValue(search)
    expect(screen.getByText(/3 payments awaiting settlement/)).toHaveTextContent(
      '3 payments awaiting settlement, ₩32,000 in total, ₩30,880 to pay out',
    )
  })

  test('a search looks among the payments the server sent, without asking again', async () => {
    const requests = fakeRoutes({ ...signedInAs(), [listRoute]: { body: [payment, another, third] } })
    const user = renderApp('/settlement')

    await user.type(await screen.findByLabelText('Payment, member or merchant ID'), '71')
    await user.click(screen.getByRole('button', { name: 'Search' }))

    await vi.waitFor(() => {
      expect(listed()).toEqual(['#10', '#12'])
    })
    expect(requests.filter((r) => r.url === '/api/payment/payment/normal-status')).toHaveLength(1)
  })

  test('a search that finds no payment says so under the totals of the whole queue', async () => {
    fakeRoutes({ ...signedInAs(), [listRoute]: { body: [payment, another] } })
    renderApp('/settlement?q=999')

    expect(await screen.findByText('No payment matches this search.')).toBeInTheDocument()
    expect(screen.getByText(/2 payments awaiting settlement/)).toBeInTheDocument()
    expect(screen.queryByText('No payments are awaiting settlement.')).not.toBeInTheDocument()
    expect(screen.queryByRole('table')).not.toBeInTheDocument()
    expect(screen.queryByRole('navigation', { name: 'Pages' })).not.toBeInTheDocument()
  })

  test('the pages hold 20 payments each, move forward and back, and stop at the first and the last', async () => {
    fakeRoutes({ ...signedInAs(), [listRoute]: { body: many(25) } })
    const user = renderApp('/settlement')

    const pages = within(await screen.findByRole('navigation', { name: 'Pages' }))
    expect(pages.getByText('Page 1 of 2')).toBeInTheDocument()
    expect(pages.getByRole('button', { name: 'Previous' })).toBeDisabled()
    expect(pages.getByRole('button', { name: 'First' })).toBeDisabled()
    expect(pages.getByText('Rows 1–20 of 25')).toBeInTheDocument()
    expect(paymentRows()).toHaveLength(20)

    await user.click(pages.getByRole('button', { name: 'Next' }))

    expect(await pages.findByText('Page 2 of 2')).toBeInTheDocument()
    expect(pages.getByRole('button', { name: 'Next' })).toBeDisabled()
    expect(pages.getByRole('button', { name: 'Last' })).toBeDisabled()
    expect(pages.getByText('Rows 21–25 of 25')).toBeInTheDocument()
    expect(listed()).toEqual(['#120', '#121', '#122', '#123', '#124'])
    expect(screen.getByText(/25 payments awaiting settlement/)).toBeInTheDocument()

    await user.click(pages.getByRole('button', { name: 'Previous' }))

    expect(await pages.findByText('Page 1 of 2')).toBeInTheDocument()
    expect(paymentRows()).toHaveLength(20)
  })

  test('the first and the last buttons jump to the ends of a long list', async () => {
    fakeRoutes({ ...signedInAs(), [listRoute]: { body: many(65) } })
    const user = renderApp('/settlement?page=2')

    const pages = within(await screen.findByRole('navigation', { name: 'Pages' }))
    await user.click(pages.getByRole('button', { name: 'Last' }))

    expect(await pages.findByText('Page 4 of 4')).toBeInTheDocument()
    expect(pages.getByText('Rows 61–65 of 65')).toBeInTheDocument()

    await user.click(pages.getByRole('button', { name: 'First' }))

    expect(await pages.findByText('Page 1 of 4')).toBeInTheDocument()
  })

  test('one page of payments needs no pager', async () => {
    fakeRoutes({ ...signedInAs(), [listRoute]: { body: many(20) } })
    renderApp('/settlement')

    expect(await screen.findByText(/20 payments awaiting settlement/)).toBeInTheDocument()
    expect(paymentRows()).toHaveLength(20)
    expect(screen.queryByRole('navigation', { name: 'Pages' })).not.toBeInTheDocument()
  })

  test('a new search returns to the first page', async () => {
    fakeRoutes({ ...signedInAs(), [listRoute]: { body: [...many(25, '71'), ...many(20, '72')] } })
    const user = renderApp('/settlement?page=3')

    expect(await screen.findByText('Page 3 of 3')).toBeInTheDocument()
    await user.type(screen.getByLabelText('Payment, member or merchant ID'), '71')
    await user.click(screen.getByRole('button', { name: 'Search' }))

    expect(await screen.findByText('Page 1 of 2')).toBeInTheDocument()
  })

  test('a page past the last says so and leads to the last page', async () => {
    fakeRoutes({ ...signedInAs(), [listRoute]: { body: many(25) } })
    const user = renderApp('/settlement?page=5')

    expect(await screen.findByText(/There is no page 5\. The list ends at page 2\./)).toBeInTheDocument()
    expect(screen.queryByRole('table')).not.toBeInTheDocument()

    await user.click(screen.getByRole('button', { name: 'Go to page 2' }))

    expect(await screen.findByText('Page 2 of 2')).toBeInTheDocument()
    expect(paymentRows()).toHaveLength(5)
  })
})
