import { fakeRoutes, jsonBody, type ReceivedRequest } from '@jaypay/api/testing'
import { waitFor, within } from '@testing-library/react'
import { describe, expect, test } from 'vitest'
import { region, renderApp, signedInRoutes } from '../test/render'

const payRoute = 'POST /api/payment/payment/request'
const merchantsRoute = 'GET /api/membership/memberships/merchants?size=50'

const merchants = [
  { membershipId: '7', name: 'Jay Coffee', corp: true },
  { membershipId: '1', name: 'Hong Gildong Trading', corp: true },
  { membershipId: '8', name: 'Seoul Books', corp: true },
]

const payRoutes = { ...signedInRoutes, [merchantsRoute]: { body: { merchants, nextBefore: null } } }

const publicId = 'pay_019b2f6c7d8e7a1b9c3d4e5f3f9c2e1b'

const payment = {
  paymentId: 10,
  publicId,
  requestId: 'r-10',
  requestMembershipId: '1',
  franchiseId: '7',
  requestPrice: 12000,
  feeRateBasisPoints: 300,
  fee: 360,
  payout: 11640,
  paymentStatus: 'PAID',
  approvedAt: '2026-11-24T10:00:00.000Z',
}

async function pay(user: ReturnType<typeof renderApp>, amount = '12000') {
  const form = await region('Pay a merchant')
  await form.findByRole('option', { name: 'Jay Coffee' })
  await user.selectOptions(form.getByLabelText('Merchant'), '7')
  await user.clear(form.getByLabelText('Amount'))
  await user.type(form.getByLabelText('Amount'), amount)
  await user.click(form.getByRole('button', { name: 'Pay' }))
  return form
}

function paymentRequests(requests: ReceivedRequest[]) {
  return requests.filter((r) => r.url.endsWith('/payment/request'))
}

describe('pay', () => {
  test('pays a merchant as the signed-in member with a JSON body and shows the receipt', async () => {
    const requests = fakeRoutes({ ...payRoutes, [payRoute]: { body: payment } })
    const user = renderApp('/pay', { signedIn: true })

    const form = await pay(user)

    const receipt = await form.findByRole('status')
    expect(receipt).toHaveTextContent('Payment approved')
    expect(within(receipt).getByText(publicId)).toHaveClass('public-id-whole')
    expect(receipt).not.toHaveTextContent('#10')
    expect(receipt).toHaveTextContent('₩12,000')
    expect(receipt).toHaveTextContent('Jay Coffee')
    const [sent] = paymentRequests(requests)
    expect(sent?.contentType).toBe('application/json')
    const { requestId, ...body } = jsonBody(sent) as Record<string, unknown>
    expect(requestId).toMatch(/^[0-9a-f-]{36}$/)
    expect(body).toEqual({ requestMembershipId: '1', franchiseId: '7', requestPrice: 12000 })
  })

  test('offers the merchants by name and not the member itself', async () => {
    fakeRoutes(payRoutes)
    renderApp('/pay', { signedIn: true })

    const form = await region('Pay a merchant')
    await form.findByRole('option', { name: 'Jay Coffee' })
    expect(form.getAllByRole('option').map((option) => option.textContent)).toEqual(['Choose a merchant', 'Jay Coffee', 'Seoul Books'])
  })

  test('tells two merchants with the same name apart by their ID', async () => {
    fakeRoutes({
      ...signedInRoutes,
      [merchantsRoute]: { body: { merchants: [...merchants, { membershipId: '9', name: 'Jay Coffee', corp: true }], nextBefore: null } },
    })
    renderApp('/pay', { signedIn: true })

    const form = await region('Pay a merchant')
    await form.findByRole('option', { name: 'Seoul Books' })
    expect(form.getAllByRole('option').map((option) => option.textContent)).toEqual([
      'Choose a merchant',
      'Jay Coffee (ID 7)',
      'Seoul Books',
      'Jay Coffee (ID 9)',
    ])
  })

  test('finds a merchant by a part of its name and says when more merchants match than it shows', async () => {
    fakeRoutes({
      ...payRoutes,
      [merchantsRoute]: { body: { merchants, nextBefore: 1 } },
      [merchantsRoute.replace('?', '?name=books&')]: { body: { merchants: [merchants[2]], nextBefore: null } },
      [merchantsRoute.replace('?', '?name=nothing&')]: { body: { merchants: [], nextBefore: null } },
    })
    const user = renderApp('/pay', { signedIn: true })

    const form = await region('Pay a merchant')
    expect(await form.findByText(/More merchants match than the 50 newest shown here/)).toBeInTheDocument()
    await user.click(form.getByLabelText('Find a merchant'))
    await user.paste('books')
    await waitFor(() => {
      expect(form.getAllByRole('option').map((option) => option.textContent)).toEqual(['Choose a merchant', 'Seoul Books'])
    })
    expect(form.queryByText(/More merchants match/)).not.toBeInTheDocument()
    await user.clear(form.getByLabelText('Find a merchant'))
    await user.paste('nothing')
    expect(await form.findByText('No merchant has a name with "nothing".')).toBeInTheDocument()
  })

  test('a search that leaves out the chosen merchant asks for a merchant again and pays nobody', async () => {
    const requests = fakeRoutes({
      ...payRoutes,
      [merchantsRoute.replace('?', '?name=books&')]: { body: { merchants: [merchants[2]], nextBefore: null } },
      [payRoute]: { body: payment },
    })
    const user = renderApp('/pay', { signedIn: true })

    const form = await region('Pay a merchant')
    await form.findByRole('option', { name: 'Jay Coffee' })
    await user.selectOptions(form.getByLabelText('Merchant'), 'Jay Coffee')
    await user.type(form.getByLabelText('Amount'), '12000')
    await user.click(form.getByLabelText('Find a merchant'))
    await user.paste('books')
    await waitFor(() => {
      expect(form.getAllByRole('option').map((option) => option.textContent)).toEqual(['Choose a merchant', 'Seoul Books'])
    })
    expect(form.getByLabelText('Merchant')).toHaveValue('')
    await user.click(form.getByRole('button', { name: 'Pay' }))
    expect(paymentRequests(requests)).toHaveLength(0)
  })

  test('says so when there is no merchant to pay', async () => {
    fakeRoutes({ ...signedInRoutes, [merchantsRoute]: { body: { merchants: [], nextBefore: null } } })
    renderApp('/pay', { signedIn: true })

    const form = await region('Pay a merchant')
    expect(await form.findByText(/No merchant takes JayPay yet/)).toBeInTheDocument()
    expect(form.queryByRole('button', { name: 'Pay' })).not.toBeInTheDocument()
  })

  test('asks for no fee rate, because the server sets it', async () => {
    fakeRoutes({ ...payRoutes })
    renderApp('/pay', { signedIn: true })

    const form = await region('Pay a merchant')
    expect(form.queryByLabelText(/fee/i)).not.toBeInTheDocument()
  })

  test('a payment above the balance shows that it was declined', async () => {
    fakeRoutes({ ...payRoutes, [payRoute]: { body: { ...payment, paymentStatus: 'FAILED', approvedAt: null } } })
    const user = renderApp('/pay', { signedIn: true })

    const form = await pay(user)

    expect(await form.findByRole('alert')).toHaveTextContent(`Payment ${publicId} was declined: your wallet holds less than ₩12,000.`)
    expect(form.queryByRole('status')).not.toBeInTheDocument()
  })

  test('a member who linked no bank account is told to link one when the server refuses the payer', async () => {
    fakeRoutes({
      ...payRoutes,
      [payRoute]: {
        status: 400,
        body: {
          error: 'INVALID_PAYER',
          message: 'The paying member does not exist or is not valid. A member is valid once it has registered a bank account.',
        },
      },
    })
    const user = renderApp('/pay', { signedIn: true })

    const form = await pay(user)

    expect(await form.findByRole('alert')).toHaveTextContent('Link a bank account first. You can pay once it is linked.')
  })

  test('an amount the server refuses shows its message', async () => {
    fakeRoutes({
      ...payRoutes,
      [payRoute]: {
        status: 400,
        body: { error: 'INVALID_AMOUNT', message: 'Send a requestPrice that is a whole number from 1 to 10000000.' },
      },
    })
    const user = renderApp('/pay', { signedIn: true })

    const form = await pay(user, '20000000')

    expect(await form.findByRole('alert')).toHaveTextContent('Send a requestPrice that is a whole number from 1 to 10000000.')
  })

  test('retrying a payment that got no answer reuses its request id so the wallet is charged once', async () => {
    const requests = fakeRoutes({ ...payRoutes, [payRoute]: { status: 503 } })
    const user = renderApp('/pay', { signedIn: true })

    for (let attempt = 0; attempt < 2; attempt++) {
      const form = await pay(user)
      await form.findByRole('alert')
    }
    await pay(user, '5000')

    await waitFor(() => {
      expect(paymentRequests(requests)).toHaveLength(3)
    })
    const ids = paymentRequests(requests).map((r) => (jsonBody(r) as { requestId: string }).requestId)
    expect(ids[1]).toBe(ids[0])
    expect(ids[2]).not.toBe(ids[0])
  })
})
