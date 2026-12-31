import { fakeRoutes } from '@jaypay/api/testing'
import { screen, within } from '@testing-library/react'
import { describe, expect, test, vi } from 'vitest'
import { renderApp, signedInAs, type TestRole } from '../test/render'

const listRoute = 'GET /api/payment/payment/normal-status?size=50'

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

function queue(payments: object[], total = payments.length, nextAfter: string | null = null) {
  return { body: { payments, nextAfter, total } }
}

function paymentRows() {
  return screen.getAllByRole('row').slice(1)
}

function listed() {
  return paymentRows().map((row) => within(row).getAllByRole('cell')[0]?.textContent)
}

describe('settlement', () => {
  test('lists the payments awaiting payout with their count and the totals of the page', async () => {
    fakeRoutes({ ...signedInAs(), [listRoute]: queue([payment, another], 120, '1764000000000000.11') })
    renderApp('/settlement')

    const row = within(await screen.findByRole('row', { name: /#10/ }))
    expect(row.getByText('#10')).toBeInTheDocument()
    expect(row.getByText('₩12,000')).toBeInTheDocument()
    expect(row.getByText('3.5%')).toBeInTheDocument()
    expect(row.getByText('₩420')).toBeInTheDocument()
    expect(row.getByText('₩11,580')).toBeInTheDocument()
    expect(row.getByText('Awaiting payout')).toBeInTheDocument()
    expect(screen.getByText(/120 payments awaiting settlement/)).toHaveTextContent(
      '120 payments awaiting settlement, the oldest first. This page holds ₩20,000 in total, ₩19,300 to pay out.',
    )
  })

  test('the paying member and the merchant open their member page', async () => {
    fakeRoutes({ ...signedInAs('VIEWER'), [listRoute]: queue([payment]) })
    renderApp('/settlement')

    const row = within(await screen.findByRole('row', { name: /#10/ }))
    expect(row.getByRole('link', { name: '1' })).toHaveAttribute('href', '/members/1')
    expect(row.getByRole('link', { name: '71' })).toHaveAttribute('href', '/members/71')
  })

  test('says that the batch pays out and the bank confirmation clears the list', async () => {
    fakeRoutes({ ...signedInAs(), [listRoute]: queue([payment]) })
    renderApp('/settlement')

    expect(
      await screen.findByText('The settlement batch pays each merchant. A payment leaves this list once the bank confirms its transfer.'),
    ).toBeInTheDocument()
  })

  test.each<TestRole>(['ADMIN', 'OPERATOR', 'VIEWER'])('%s can only read the queue', async (role) => {
    const requests = fakeRoutes({ ...signedInAs(role), [listRoute]: queue([payment]) })
    renderApp('/settlement')

    const row = within(await screen.findByRole('row', { name: /#10/ }))
    expect(row.queryByRole('button')).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Mark settled' })).not.toBeInTheDocument()
    expect(requests.filter((r) => r.url.startsWith('/api/payment/')).map((r) => r.method)).toEqual(['GET'])
  })

  test('an empty queue says nothing is waiting', async () => {
    fakeRoutes({ ...signedInAs(), [listRoute]: queue([]) })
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
  ])('a search link by %s lists only what it finds on the page and keeps the count of the whole queue', async (_, search, found) => {
    fakeRoutes({ ...signedInAs(), [listRoute]: queue([payment, another, third], 90) })
    renderApp(`/settlement?q=${encodeURIComponent(search)}`)

    await screen.findByRole('table')
    expect(listed()).toEqual(found)
    expect(screen.getByLabelText('Payment, member or merchant ID on this page')).toHaveValue(search)
    expect(screen.getByText(/90 payments awaiting settlement/)).toBeInTheDocument()
  })

  test('a search looks among the payments of the page, without asking again', async () => {
    const requests = fakeRoutes({ ...signedInAs(), [listRoute]: queue([payment, another, third]) })
    const user = renderApp('/settlement')

    await user.type(await screen.findByLabelText('Payment, member or merchant ID on this page'), '71')
    await user.click(screen.getByRole('button', { name: 'Search' }))

    await vi.waitFor(() => {
      expect(listed()).toEqual(['#10', '#12'])
    })
    expect(requests.filter((r) => r.url.startsWith('/api/payment/payment/normal-status'))).toHaveLength(1)
  })

  test('shows the public id of a payment first and its internal id next to it, and a search takes either', async () => {
    const publicId = 'pay_019b2f6c7d8e7a1b9c3d4e5f3f9c2e1b'
    fakeRoutes({ ...signedInAs(), [listRoute]: queue([{ ...payment, publicId }, another, third]) })
    const user = renderApp('/settlement')

    const row = within(await screen.findByRole('row', { name: /#10/ }))
    expect(row.getByRole('button', { name: publicId })).toHaveTextContent('pay_019b…3f9c2e1b')
    expect(row.getByText('#10')).toBeInTheDocument()
    const search = screen.getByLabelText('Payment, member or merchant ID on this page')
    await user.click(search)
    await user.paste(`  ${publicId}  `)
    await user.click(screen.getByRole('button', { name: 'Search' }))
    await vi.waitFor(() => {
      expect(paymentRows()).toHaveLength(1)
    })
    expect(within(paymentRows()[0] as HTMLElement).getByText('#10')).toBeInTheDocument()
    await user.clear(screen.getByLabelText('Payment, member or merchant ID on this page'))
    await user.type(screen.getByLabelText('Payment, member or merchant ID on this page'), '11')
    await user.click(screen.getByRole('button', { name: 'Search' }))
    await vi.waitFor(() => {
      expect(listed()).toEqual(['#11'])
    })
  })

  test('a search that finds no payment on the page says so under the count of the whole queue', async () => {
    fakeRoutes({ ...signedInAs(), [listRoute]: queue([payment, another]) })
    renderApp('/settlement?q=999')

    expect(await screen.findByText('No payment on this page matches this search.')).toBeInTheDocument()
    expect(screen.getByText(/2 payments awaiting settlement/)).toBeInTheDocument()
    expect(screen.queryByText('No payments are awaiting settlement.')).not.toBeInTheDocument()
    expect(screen.queryByRole('table')).not.toBeInTheDocument()
  })

  test('the next page starts after the mark of the page before and the oldest page comes back', async () => {
    const mark = '1764000000000000.11'
    fakeRoutes({
      ...signedInAs(),
      [listRoute]: queue([payment, another], 3, mark),
      [`${listRoute}&after=${encodeURIComponent(mark)}`]: queue([third], 3),
    })
    const user = renderApp('/settlement')

    const pages = within(await screen.findByRole('navigation', { name: 'Pages of the payments awaiting settlement' }))
    expect(pages.getByRole('button', { name: 'Oldest' })).toBeDisabled()
    await vi.waitFor(() => {
      expect(listed()).toEqual(['#10', '#11'])
    })

    await user.click(pages.getByRole('button', { name: 'Next' }))

    await vi.waitFor(() => {
      expect(listed()).toEqual(['#12'])
    })
    expect(pages.getByRole('button', { name: 'Next' })).toBeDisabled()

    await user.click(pages.getByRole('button', { name: 'Oldest' }))

    await vi.waitFor(() => {
      expect(listed()).toEqual(['#10', '#11'])
    })
  })

  test('one page of payments needs no pager', async () => {
    fakeRoutes({ ...signedInAs(), [listRoute]: queue([payment, another]) })
    renderApp('/settlement')

    expect(await screen.findByText(/2 payments awaiting settlement/)).toBeInTheDocument()
    expect(screen.queryByRole('navigation', { name: 'Pages of the payments awaiting settlement' })).not.toBeInTheDocument()
  })
})
