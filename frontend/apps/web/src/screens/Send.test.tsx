import { fakeRoutes, jsonBody, type ReceivedRequest } from '@jaypay/api/testing'
import { waitFor, within } from '@testing-library/react'
import { describe, expect, test } from 'vitest'
import { region, renderApp, signedInRoutes } from '../test/render'

function remittancePage(rows: unknown[], nextBefore: string | null = null) {
  return { remittances: rows, nextBefore }
}

const remitRoute = 'POST /api/remittance/remittance/request'
const sentRoute = 'GET /api/remittance/remittance/1?size=50'

const sendRoutes = {
  ...signedInRoutes,
  [sentRoute]: { body: remittancePage([]) },
  'GET /api/membership/memberships/1/name': { body: { membershipId: '1', name: 'Hong Gildong', corp: false } },
  'GET /api/membership/memberships/2/name': { body: { membershipId: '2', name: 'Kim Minji', corp: false } },
  'GET /api/membership/memberships/3/name': { body: { membershipId: '3', name: 'Park Jisoo', corp: false } },
}

const remittance = {
  remittanceId: '7c6f2a52-1b0e-4c1f-9a51-0d3b8f0e2a11',
  requestId: 'r-5',
  fromMembershipId: '1',
  remittanceType: 0,
  toMembershipId: '2',
  toBankName: null,
  toBankAccountNumber: null,
  amount: 5000,
  remittanceStatus: 'COMPLETED',
  requestedAt: '2026-11-24T10:00:00.000Z',
}

async function sendToMember(user: ReturnType<typeof renderApp>, amount = '5000') {
  const form = await region('Send money')
  await user.clear(form.getByLabelText('Recipient membership ID'))
  await user.type(form.getByLabelText('Recipient membership ID'), '2')
  await form.findByText('Kim Minji')
  await user.clear(form.getByLabelText('Amount'))
  await user.type(form.getByLabelText('Amount'), amount)
  await user.click(form.getByRole('button', { name: 'Send money' }))
  return form
}

function remittanceRequests(requests: ReceivedRequest[]) {
  return requests.filter((r) => r.url.endsWith('/remittance/request'))
}

describe('send money', () => {
  test('sends money to another member from the signed-in member with a request id', async () => {
    const requests = fakeRoutes({ ...sendRoutes, [remitRoute]: { body: remittance } })
    const user = renderApp('/send', { signedIn: true })

    const form = await sendToMember(user)

    expect(await form.findByRole('status')).toHaveTextContent('Sent ₩5,000 to Kim Minji.')
    const [sent] = remittanceRequests(requests)
    expect(sent?.contentType).toBe('application/json')
    const { requestId, ...body } = jsonBody(sent) as Record<string, unknown>
    expect(requestId).toMatch(/^[0-9a-f-]{36}$/)
    expect(body).toEqual({ fromMembershipId: '1', amount: 5000, remittanceType: 0, toMembershipId: '2' })
  })

  test('offers the members the member sent money to before, newest first', async () => {
    fakeRoutes({
      ...sendRoutes,
      [sentRoute]: {
        body: remittancePage([
          { ...remittance, toMembershipId: '3' },
          { ...remittance, fromMembershipId: '4', toMembershipId: '1' },
          { ...remittance, remittanceType: 1, toMembershipId: null, toBankName: 'Shinhan Bank', toBankAccountNumber: '987-654' },
          { ...remittance, toMembershipId: '2' },
          { ...remittance, toMembershipId: '3' },
        ]),
      },
    })
    const user = renderApp('/send', { signedIn: true })

    const form = await region('Send money')
    const recent = within(await form.findByRole('group', { name: 'Recent recipients' }))
    await waitFor(() => {
      expect(recent.getAllByRole('button').map((button) => button.textContent)).toEqual(['Park Jisoo', 'Kim Minji'])
    })
    await user.click(recent.getByRole('button', { name: 'Kim Minji' }))

    expect(form.getByLabelText('Recipient membership ID')).toHaveValue('2')
    expect(await form.findByText('Kim Minji', { selector: '.recipient strong' })).toBeInTheDocument()
  })

  test('an id of no member who can receive says that a member receives once it linked a bank account, and sends nothing', async () => {
    const requests = fakeRoutes(sendRoutes)
    const user = renderApp('/send', { signedIn: true })

    const form = await region('Send money')
    await user.type(form.getByLabelText('Recipient membership ID'), '9')
    await user.type(form.getByLabelText('Amount'), '5000')

    expect(
      await form.findByText(
        'No JayPay member with the ID 9 can receive money. A member receives money once it has linked a bank account.',
      ),
    ).toBeInTheDocument()
    expect(form.getByRole('button', { name: 'Send money' })).toBeDisabled()
    expect(remittanceRequests(requests)).toEqual([])
  })

  test('the member cannot send money to their own id', async () => {
    fakeRoutes(sendRoutes)
    const user = renderApp('/send', { signedIn: true })

    const form = await region('Send money')
    await user.type(form.getByLabelText('Recipient membership ID'), '1')

    expect(await form.findByText('This is your own ID. Send money to another member.')).toBeInTheDocument()
    expect(form.getByRole('button', { name: 'Send money' })).toBeDisabled()
  })

  test('an ID typed with leading zeros is the member of the ID without them', async () => {
    const requests = fakeRoutes({ ...sendRoutes, [remitRoute]: { body: remittance } })
    const user = renderApp('/send', { signedIn: true })

    const form = await region('Send money')
    await user.type(form.getByLabelText('Recipient membership ID'), '01')
    expect(await form.findByText('This is your own ID. Send money to another member.')).toBeInTheDocument()

    await user.clear(form.getByLabelText('Recipient membership ID'))
    await user.type(form.getByLabelText('Recipient membership ID'), '002')
    await form.findByText('Kim Minji')
    await user.type(form.getByLabelText('Amount'), '5000')
    await user.click(form.getByRole('button', { name: 'Send money' }))

    await form.findByRole('status')
    expect(jsonBody(remittanceRequests(requests)[0])).toMatchObject({ toMembershipId: '2' })
    expect(requests.filter((r) => r.url.endsWith('/name')).map((r) => r.url)).toEqual(['/api/membership/memberships/2/name'])
  })

  test('sends money to a bank account', async () => {
    const requests = fakeRoutes({
      ...sendRoutes,
      [remitRoute]: {
        body: { ...remittance, remittanceType: 1, toMembershipId: null, toBankName: 'Shinhan Bank', toBankAccountNumber: '987-654' },
      },
    })
    const user = renderApp('/send', { signedIn: true })

    const form = await region('Send money')
    await user.click(form.getByLabelText('Bank account'))
    expect(form.queryByLabelText('Recipient membership ID')).not.toBeInTheDocument()
    await user.type(form.getByLabelText('Bank name'), 'Shinhan Bank')
    await user.type(form.getByLabelText('Account number'), '987-654')
    await user.type(form.getByLabelText('Amount'), '5000')
    await user.click(form.getByRole('button', { name: 'Send money' }))

    expect(await form.findByRole('status')).toHaveTextContent('Sent ₩5,000 to Shinhan Bank 987-654.')
    const { requestId, ...body } = jsonBody(remittanceRequests(requests)[0]) as Record<string, unknown>
    expect(requestId).toMatch(/^[0-9a-f-]{36}$/)
    expect(body).toEqual({
      fromMembershipId: '1',
      amount: 5000,
      remittanceType: 1,
      toBankName: 'Shinhan Bank',
      toBankAccountNumber: '987-654',
    })
  })

  test('a remittance above the balance shows that it was declined', async () => {
    fakeRoutes({ ...sendRoutes, [remitRoute]: { body: { ...remittance, remittanceStatus: 'FAILED' } } })
    const user = renderApp('/send', { signedIn: true })

    const form = await sendToMember(user)

    expect(await form.findByRole('alert')).toHaveTextContent('The remittance was declined: your wallet holds less than ₩5,000.')
    expect(form.queryByRole('status')).not.toBeInTheDocument()
  })

  test('a remittance that could not be delivered says the money is back in the wallet', async () => {
    fakeRoutes({ ...sendRoutes, [remitRoute]: { body: { ...remittance, remittanceStatus: 'REFUNDED' } } })
    const user = renderApp('/send', { signedIn: true })

    const form = await sendToMember(user)

    expect(await form.findByRole('alert')).toHaveTextContent(
      'The money could not be delivered to Kim Minji. ₩5,000 is back in your wallet.',
    )
  })

  test('a bank transfer the bank has not confirmed says it will not be sent twice', async () => {
    fakeRoutes({
      ...sendRoutes,
      [remitRoute]: {
        body: {
          ...remittance,
          remittanceType: 1,
          toMembershipId: null,
          toBankName: 'Shinhan Bank',
          toBankAccountNumber: '987-654',
          remittanceStatus: 'TRANSFERRING',
        },
      },
    })
    const user = renderApp('/send', { signedIn: true })

    const form = await sendToMember(user)

    expect(await form.findByRole('status')).toHaveTextContent(
      '₩5,000 left your wallet, and the bank has not confirmed the transfer yet. It will not be sent twice.',
    )
  })

  test('a member who linked no bank account is told to link one when the server refuses the sender', async () => {
    fakeRoutes({
      ...sendRoutes,
      [remitRoute]: {
        status: 400,
        body: {
          error: 'INVALID_SENDER',
          message: 'The sending member does not exist or is not valid. A member is valid once it has registered a bank account.',
        },
      },
    })
    const user = renderApp('/send', { signedIn: true })

    const form = await sendToMember(user)

    expect(await form.findByRole('alert')).toHaveTextContent('Link a bank account first. You can send money once it is linked.')
  })

  test('a remittance the server refuses shows its message', async () => {
    fakeRoutes({
      ...sendRoutes,
      [remitRoute]: {
        status: 400,
        body: { error: 'INVALID_RECEIVER', message: 'Send the money to a member other than the sender.' },
      },
    })
    const user = renderApp('/send', { signedIn: true })

    const form = await sendToMember(user)

    expect(await form.findByRole('alert')).toHaveTextContent('Send the money to a member other than the sender.')
  })

  test('retrying a remittance that got no answer reuses its request id so the money moves once', async () => {
    const requests = fakeRoutes({ ...sendRoutes, [remitRoute]: { status: 503 } })
    const user = renderApp('/send', { signedIn: true })

    for (let attempt = 0; attempt < 2; attempt++) {
      const form = await sendToMember(user)
      await form.findByRole('alert')
    }
    await sendToMember(user, '6000')

    await waitFor(() => {
      expect(remittanceRequests(requests)).toHaveLength(3)
    })
    const ids = remittanceRequests(requests).map((r) => (jsonBody(r) as { requestId: string }).requestId)
    expect(ids[1]).toBe(ids[0])
    expect(ids[2]).not.toBe(ids[0])
  })
})
