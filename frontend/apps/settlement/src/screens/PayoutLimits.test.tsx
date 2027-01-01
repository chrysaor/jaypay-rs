import { fakeServer, heldReply, jsonBody, type ReceivedRequest, type Reply } from '@jaypay/api/testing'
import { onlineManager } from '@tanstack/react-query'
import { cleanup, screen, waitFor, within } from '@testing-library/react'
import { afterEach, describe, expect, test, vi } from 'vitest'
import { leaveFor } from '../leave'
import { pendingKey, region, renderApp, signedInAs, type TestRole } from '../test/render'

const merchant = '1009001'
const path = '/api/payment/settlement/payout-limits'
const readRoute = `GET ${path}?merchantId=${merchant}`
const changesRoute = `GET ${path}/changes?size=50&merchantId=${merchant}`
const recentRoute = `GET ${path}/changes?size=50`
const changeRoute = `POST ${path}`
const page = `/payout-limits?merchant=${merchant}`

const limit = {
  merchantId: merchant,
  currency: 'KRW',
  applied: 1_000_000,
  own: null as number | null,
  default: 1_000_000,
  largestByOnePerson: 50_000_000,
  smallerTotal: 80_000_000,
  wait: null as object | null,
}

const ownLimit = { ...limit, applied: 7_000_000, own: 7_000_000 }

const wait = {
  reason: 'OVER_THE_MAXIMUM',
  amount: 12_000_000,
  since: '2027-01-05T00:01:00Z',
  notedAt: '2027-01-05T00:06:00Z',
  stuck: true,
}

const byOnePerson = {
  by: 'ONE_PERSON',
  changeNumber: 3,
  commandKey: 'key-3',
  merchantId: merchant,
  currency: 'KRW',
  ownBefore: null,
  ownAfter: 20_000_000,
  defaultThen: 1_000_000,
  staff: 'manager-kim',
  reasonCode: 'CUSTOMER_REQUEST',
  reason: 'Sales of the new season',
  reference: 'CASE-7',
  changedAt: '2027-01-05T00:10:00Z',
}

const byTwoLogins = {
  by: 'TWO_LOGINS',
  requestKey: 'request-9',
  version: 4,
  merchantId: '1009002',
  currency: 'KRW',
  ownBefore: 5_000_000,
  ownAfter: 60_000_000,
  requestedBy: 'asker_lee',
  approvedBy: 'approver_park',
  reason: 'Above what one person may set',
  reference: 'CASE-8',
  changedAt: '2027-01-04T00:10:00Z',
}

const noChanges = { body: { changes: [], nextBefore: null } }

type Served = Partial<Record<string, Reply | Promise<Reply> | (Reply | Promise<Reply>)[]>>

function serve(served: Served, role: TestRole = 'settlement-manager') {
  const routes: Served = {
    ...signedInAs(role, ['finance']),
    [readRoute]: { body: limit },
    [changesRoute]: noChanges,
    [recentRoute]: noChanges,
    ...served,
  }
  return fakeServer((request) => {
    const answer = routes[`${request.method} ${request.url}`] ?? { status: 404 }
    if (!Array.isArray(answer)) return answer
    return (answer.length > 1 ? answer.shift() : answer[0]) ?? { status: 404 }
  })
}

function sentTo(received: ReceivedRequest[]) {
  return received.filter((request) => `${request.method} ${request.url}` === changeRoute).map((request) => jsonBody(request) as Record<string, unknown>)
}

function readsOf(received: ReceivedRequest[], route: string) {
  return received.filter((request) => `${request.method} ${request.url}` === route).length
}

const refusal = (status: number, error: string, message = 'Words of the service.') => ({ status, body: { error, message } })

const amountField = () => screen.findByLabelText('New largest batch in won')
const reasonField = () => screen.getByLabelText('Reason for this change')
const change = () => screen.getByRole('button', { name: 'Change the limit' })
const again = () => screen.findByRole('button', { name: 'Send the same change again' })

async function fillIn(user: ReturnType<typeof renderApp>, amount = '20000000') {
  await user.type(await amountField(), amount)
  await user.type(reasonField(), 'Sales of the new season')
}

describe('what a limit is', () => {
  test('a merchant is found by its number, and the address keeps it', async () => {
    const received = serve({})
    const user = renderApp('/payout-limits')
    await user.type(await screen.findByLabelText('Merchant id'), ` ${merchant} `)
    await user.click(screen.getByRole('button', { name: 'Find' }))

    expect(await screen.findByRole('region', { name: `Limit of merchant ${merchant}` })).toBeInTheDocument()
    expect(readsOf(received, readRoute)).toBe(1)
  })

  test('shows a limit that follows the default with what bounds it', async () => {
    serve({})
    renderApp(page)
    const card = await region(`Limit of merchant ${merchant}`)
    const fact = (name: string) => card.getByText(name).nextElementSibling
    expect(fact('Largest batch now')).toHaveTextContent('₩1,000,000')
    expect(fact('Whose limit')).toHaveTextContent('The default of every merchant')
    expect(fact('Most one person may set')).toHaveTextContent('₩50,000,000')
    expect(fact('Smaller of the two total limits')).toHaveTextContent('₩80,000,000')
    expect(fact('Waits for')).toHaveTextContent('Nothing')
  })

  test('shows a limit of its own beside the default', async () => {
    serve({ [readRoute]: { body: ownLimit } })
    renderApp(page)
    const card = await region(`Limit of merchant ${merchant}`)
    expect(card.getByText('Largest batch now').nextElementSibling).toHaveTextContent('₩7,000,000')
    expect(card.getByText('Whose limit').nextElementSibling).toHaveTextContent('Its own')
    expect(card.getByText('Default').nextElementSibling).toHaveTextContent('₩1,000,000')
  })

  test('shows what the payout waits for with its amount and the time that amount is from', async () => {
    serve({ [readRoute]: { body: { ...limit, wait } } })
    renderApp(page)
    const waits = (await region(`Limit of merchant ${merchant}`)).getByText('Waits for').nextElementSibling
    expect(waits).toHaveTextContent('The amount is over the largest that one batch may send')
    expect(waits).toHaveTextContent('₩12,000,000 when the last run looked, Jan 5, 2027, 12:06 AM UTC')
  })

  test('says of a wait for another reason that a limit does not end it', async () => {
    serve({ [readRoute]: { body: { ...limit, wait: { ...wait, reason: 'BLOCKED', amount: 90_000_000 } } } })
    renderApp(page)
    const waits = (await region(`Limit of merchant ${merchant}`)).getByText('Waits for').nextElementSibling
    expect(waits).toHaveTextContent('A larger limit does not end this wait.')
    expect(await amountField()).toBeInTheDocument()
  })

  test('says that a payout the limit now covers leaves after the next run, because the wait is from before', async () => {
    serve({ [readRoute]: { body: { ...ownLimit, applied: 20_000_000, own: 20_000_000, wait } } })
    renderApp(page)
    const waits = (await region(`Limit of merchant ${merchant}`)).getByText('Waits for').nextElementSibling
    expect(waits).toHaveTextContent('The limit now covers this amount. The payout leaves after the next payout runs')
  })

  test.each([9_007_199_254_740_992, 1.5])('reads no amount that is not a safe whole number, such as %d', async (applied) => {
    serve({ [readRoute]: { body: { ...limit, applied } } })
    renderApp(page)
    expect(await screen.findByRole('alert')).toHaveTextContent('applied')
    expect(screen.queryByLabelText('New largest batch in won')).not.toBeInTheDocument()
  })

  test('a version without the feature says so instead of an error', async () => {
    serve({ [readRoute]: { status: 404, body: { status: 404, error: 'Not Found', path: '/settlement/payout-limits' } } })
    renderApp(page)
    expect(await screen.findByText(/The version that answered has no payout limits yet/)).toBeInTheDocument()
    expect(screen.queryByRole('alert')).not.toBeInTheDocument()
  })

  test('a number that is no merchant shows what the service says', async () => {
    serve({ [readRoute]: refusal(404, 'MERCHANT_NOT_FOUND', 'The merchantId names no merchant.') })
    renderApp(page)
    expect(await screen.findByRole('alert')).toHaveTextContent('The merchantId names no merchant.')
    expect(screen.queryByText(/has no payout limits yet/)).not.toBeInTheDocument()
  })
})

describe('who changes a limit', () => {
  test.each<TestRole>(['settlement-viewer', 'settlement-operator'])('a %s reads by the number it typed, and has no form', async (role) => {
    const received = serve(
      {
        [readRoute]: { body: { ...limit, merchantId: '10••••01', wait: { ...wait, amount: 90_000_000 } } },
        [changesRoute]: { body: { changes: [{ ...byOnePerson, merchantId: '10••••01' }], nextBefore: null } },
      },
      role,
    )
    renderApp(page)
    expect(await screen.findByRole('region', { name: `Limit of merchant ${merchant}` })).toBeInTheDocument()
    expect(await screen.findByText('manager-kim')).toBeInTheDocument()
    expect(readsOf(received, changesRoute)).toBe(1)
    expect(screen.getByText(/Only a settlement manager changes it/)).toBeInTheDocument()
    expect(screen.queryByLabelText('New largest batch in won')).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: /change/i })).toHaveTextContent('Recent changes')
  })

  test.each(['OVER_THE_MAXIMUM', 'LIMIT_NOT_APPROVED'])(
    'a payout that waits with %s above what one person may set gets the way of two people in place of the form',
    async (reason) => {
      serve({ [readRoute]: { body: { ...limit, wait: { ...wait, reason, amount: 50_000_001 } } } })
      renderApp(page)
      const card = await region('Change the limit')
      expect(card.getByText(/₩50,000,001/)).toHaveTextContent('₩50,000,000')
      expect(card.getByText(/Two people/)).toBeInTheDocument()
      expect(card.getByRole('link', { name: 'Change the limits of the payouts' })).toHaveAttribute(
        'href',
        'https://github.com/chrysaor/jaypay-rs/blob/main/docs/runbooks/payout-budget-limits.md',
      )
      expect(screen.queryByLabelText('New largest batch in won')).not.toBeInTheDocument()
    },
  )

  test('a payout that waits with exactly what one person may set keeps the form', async () => {
    serve({ [readRoute]: { body: { ...limit, wait: { ...wait, amount: 50_000_000 } } } })
    renderApp(page)
    expect(await amountField()).toBeInTheDocument()
  })

  test('while nothing is approved for one person, only the way back to the default is open', async () => {
    serve({ [readRoute]: { body: { ...ownLimit, largestByOnePerson: 0 } } })
    renderApp(page)
    expect(await screen.findByRole('radio', { name: /Back to the default/ })).toBeChecked()
    expect(screen.queryByLabelText('New largest batch in won')).not.toBeInTheDocument()
    expect(screen.getByText(/One person may set no limit yet/)).toBeInTheDocument()
  })

  test('while nothing is approved for one person and the merchant follows the default, there is no form', async () => {
    serve({ [readRoute]: { body: { ...limit, largestByOnePerson: 0 } } })
    renderApp(page)
    expect(await screen.findByText(/One person may set no limit yet/)).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Change the limit' })).not.toBeInTheDocument()
  })
})

describe('a change', () => {
  test('shows the limit before and after, and expects null of a merchant without its own limit', async () => {
    const received = serve({ [changeRoute]: { body: byOnePerson } })
    const user = renderApp(page)
    await amountField()
    expect(change()).toBeDisabled()
    await fillIn(user)
    await user.selectOptions(screen.getByLabelText('Reason code for this change'), 'CUSTOMER_REQUEST')
    await user.type(screen.getByLabelText('Reference for this change'), 'CASE-7')
    expect(screen.getByText('Before').nextElementSibling).toHaveTextContent('₩1,000,000, the default')
    expect(screen.getByText('After').nextElementSibling).toHaveTextContent('₩20,000,000, its own')
    await user.click(change())

    expect(await screen.findByText(/The change is kept/)).toBeInTheDocument()
    expect(sentTo(received)).toEqual([
      {
        merchantId: merchant,
        commandKey: expect.stringMatching(/^[A-Za-z0-9_-]{1,64}$/) as string,
        expectedMaximum: null,
        maximum: 20_000_000,
        reasonCode: 'CUSTOMER_REQUEST',
        reason: 'Sales of the new season',
        reference: 'CASE-7',
      },
    ])
  })

  test('expects the own limit it read, and not the default', async () => {
    const received = serve({ [readRoute]: { body: ownLimit }, [changeRoute]: { body: { ...byOnePerson, ownBefore: 7_000_000 } } })
    const user = renderApp(page)
    await fillIn(user)
    await user.click(change())
    await screen.findByText(/The change is kept/)
    expect(sentTo(received)[0]).toMatchObject({ expectedMaximum: 7_000_000, maximum: 20_000_000 })
  })

  test('goes back to the default without an amount', async () => {
    const received = serve({
      [readRoute]: { body: ownLimit },
      [changeRoute]: { body: { ...byOnePerson, ownBefore: 7_000_000, ownAfter: null } },
    })
    const user = renderApp(page)
    await user.click(await screen.findByRole('radio', { name: 'Back to the default, ₩1,000,000' }))
    await user.type(reasonField(), 'The season is over')
    expect(screen.getByText('Before').nextElementSibling).toHaveTextContent('₩7,000,000, its own')
    expect(screen.getByText('After').nextElementSibling).toHaveTextContent('₩1,000,000, the default')
    await user.click(change())

    expect(await screen.findByText(/The change is kept/)).not.toHaveTextContent('next payout runs')
    const [sent] = sentTo(received)
    expect(sent).toMatchObject({ toDefault: true, expectedMaximum: 7_000_000 })
    expect(sent).not.toHaveProperty('maximum')
  })

  test('offers no way back to a merchant that follows the default', async () => {
    serve({})
    renderApp(page)
    await amountField()
    expect(screen.queryByRole('radio', { name: /Back to the default/ })).not.toBeInTheDocument()
  })

  test('after a raise says that the payout leaves after the next runs, reads again and empties the form', async () => {
    const received = serve({ [changeRoute]: { body: byOnePerson } })
    const user = renderApp(page)
    await fillIn(user)
    await user.click(change())
    expect(await screen.findByText(/The change is kept/)).toHaveTextContent('leaves after the next payout runs')
    await waitFor(() => {
      expect(readsOf(received, readRoute)).toBe(2)
      expect(readsOf(received, changesRoute)).toBe(2)
    })
    expect(await amountField()).toHaveValue('')
    expect(reasonField()).toHaveValue('')
  })

  test.each([
    ['1.5', /whole number of won/],
    ['1e6', /whole number of won/],
    ['-5', /whole number of won/],
    ['0', /whole number of won/],
    ['5,000', /whole number of won/],
    ['100000000001', /One transfer carries at most ₩100,000,000,000/],
    ['9007199254740993', /One transfer carries at most ₩100,000,000,000/],
    ['50000001', /above ₩50,000,000, the most one person may set/],
    ['1000000', /already/],
  ])('does not send %s and says why', async (amount, why) => {
    serve({ [readRoute]: { body: amount === '1000000' ? { ...limit, own: 1_000_000 } : limit } })
    const user = renderApp(page)
    await fillIn(user, amount)
    expect(screen.getByText(why)).toBeInTheDocument()
    expect(change()).toBeDisabled()
  })

  test('does not send a limit above the smaller total', async () => {
    serve({ [readRoute]: { body: { ...limit, smallerTotal: 30_000_000 } } })
    const user = renderApp(page)
    await fillIn(user, '30000001')
    expect(screen.getByText(/above ₩30,000,000, the smaller of the two total limits/)).toBeInTheDocument()
    expect(change()).toBeDisabled()
  })

  test('says before the send that a limit below the payout that waits leaves it waiting', async () => {
    serve({ [readRoute]: { body: { ...limit, wait } } })
    const user = renderApp(page)
    await fillIn(user, '11999999')
    expect(screen.getByText(/so it keeps waiting/)).toHaveTextContent('₩12,000,000')
    expect(change()).toBeEnabled()
  })

  test('is not sent twice while the answer is awaited', async () => {
    const held = heldReply()
    const received = serve({ [changeRoute]: held.reply })
    const user = renderApp(page)
    await fillIn(user)
    await user.click(change())
    expect(change()).toBeDisabled()
    await user.click(change())
    held.release({ body: byOnePerson })
    await screen.findByText(/The change is kept/)
    expect(sentTo(received)).toHaveLength(1)
  })
})

describe('a change without a clear answer', () => {
  afterEach(() => {
    onlineManager.setOnline(true)
  })

  test('a browser that is offline says so at once and sends nothing by itself when it is online again', async () => {
    const received = serve({ [changeRoute]: 'unreachable' })
    const user = renderApp(page)
    await fillIn(user)
    onlineManager.setOnline(false)
    await user.click(change())
    expect(await screen.findByText(/may have changed/)).toBeInTheDocument()
    const reads = readsOf(received, readRoute)
    onlineManager.setOnline(true)
    await waitFor(() => {
      expect(readsOf(received, readRoute)).toBeGreaterThan(reads)
    })
    expect(sentTo(received)).toHaveLength(1)
  })

  test.each<[string, Reply]>([
    ['PAYOUT_LIMIT_NOT_CONFIRMED', refusal(503, 'PAYOUT_LIMIT_NOT_CONFIRMED')],
    ['a lost connection', 'unreachable'],
    ['a 404 without a code', { status: 404 }],
    ['a 502 of the gateway', { status: 502, text: 'bad gateway' }],
    ['a 503 without a code', { status: 503, text: 'no healthy upstream' }],
    ['a 500 without a code', { status: 500 }],
    ['an answer that cannot be read', { text: 'cut off' }],
  ])('after %s it may have changed, and the same change goes again under the same key only when a person sends it', async (_, reply) => {
    const received = serve({ [changeRoute]: [reply, { body: byOnePerson }] })
    const user = renderApp(page)
    await fillIn(user)
    await user.click(change())

    const notice = await screen.findByText(/may have changed/)
    expect(document.body).not.toHaveTextContent(/nothing changed|not changed/i)
    expect(await amountField()).toHaveValue('20000000')
    expect(reasonField()).toHaveValue('Sales of the new season')
    expect(sentTo(received)).toHaveLength(1)
    expect(notice).toHaveTextContent(String(sentTo(received)[0]?.commandKey))

    await user.click(await again())
    expect(await screen.findByText(/The change is kept/)).toBeInTheDocument()
    const [first, second] = sentTo(received)
    expect(second).toEqual(first)
    expect(sentTo(received)).toHaveLength(2)
  })

  test('the same change keeps what it expected, also when the limit was read again meanwhile', async () => {
    const received = serve({
      [readRoute]: [{ body: limit }, { body: { ...limit, applied: 20_000_000, own: 20_000_000 } }],
      [changeRoute]: [refusal(503, 'PAYOUT_LIMIT_NOT_CONFIRMED'), { body: byOnePerson }],
    })
    const user = renderApp(page)
    await fillIn(user)
    await user.click(change())
    await waitFor(() => {
      expect(screen.getByText('Largest batch now').nextElementSibling).toHaveTextContent('₩20,000,000')
    })
    expect(screen.getByText('Before').nextElementSibling).toHaveTextContent('₩1,000,000, the default')
    await user.click(await again())
    await screen.findByText(/The change is kept/)
    expect(sentTo(received)[1]).toEqual(sentTo(received)[0])
  })

  test('the same change can be sent again while the limit itself cannot be read', async () => {
    const received = serve({
      [readRoute]: [{ body: limit }, 'unreachable'],
      [changeRoute]: ['unreachable', { body: byOnePerson }],
    })
    const user = renderApp(page)
    await fillIn(user)
    await user.click(change())
    expect(await screen.findByText('Could not reach the server.')).toBeInTheDocument()
    await user.click(await again())
    await screen.findByText(/The change is kept/)
    expect(sentTo(received)[1]).toEqual(sentTo(received)[0])
  })

  test('a payout found to wait above what one person may set does not take the same change away', async () => {
    serve({
      [readRoute]: [{ body: limit }, { body: { ...limit, wait: { ...wait, amount: 60_000_000 } } }],
      [changeRoute]: refusal(503, 'PAYOUT_LIMIT_NOT_CONFIRMED'),
    })
    const user = renderApp(page)
    await fillIn(user)
    await user.click(change())
    expect(await screen.findByRole('note', { name: 'A change by two people' })).toHaveTextContent('₩60,000,000')
    expect(await again()).toBeEnabled()
    expect(await amountField()).toHaveValue('20000000')
  })

  test('a look at the recent changes keeps the same change', async () => {
    const received = serve({ [changeRoute]: [refusal(503, 'PAYOUT_LIMIT_NOT_CONFIRMED'), { body: byOnePerson }] })
    const user = renderApp(page)
    await fillIn(user)
    await user.click(change())
    await again()
    await user.click(screen.getByRole('button', { name: 'Recent changes' }))
    await user.click(await screen.findByRole('button', { name: 'One merchant' }))
    await user.click(await again())
    await screen.findByText(/The change is kept/)
    expect(sentTo(received)[1]).toEqual(sentTo(received)[0])
  })

  test('after PAYOUT_LIMIT_NOT_COMMITTED nothing changed yet, and the same change goes again under the same key', async () => {
    const received = serve({ [changeRoute]: [refusal(503, 'PAYOUT_LIMIT_NOT_COMMITTED'), { body: byOnePerson }] })
    const user = renderApp(page)
    await fillIn(user)
    await user.click(change())
    expect(await screen.findByText(/Nothing changed yet/)).toBeInTheDocument()
    expect(sentTo(received)).toHaveLength(1)
    await user.click(await again())
    await screen.findByText(/The change is kept/)
    expect(sentTo(received)[1]).toEqual(sentTo(received)[0])
  })

  test.each([refusal(503, 'PAYOUT_LIMIT_NOT_COMMITTED'), refusal(403, 'VIEW_NOT_OPEN')])(
    'once it may have changed, a later answer that does not judge the change leaves it open',
    async (later) => {
      const received = serve({ [changeRoute]: [refusal(503, 'PAYOUT_LIMIT_NOT_CONFIRMED'), later] })
      const user = renderApp(page)
      await fillIn(user)
      await user.click(change())
      await user.click(await again())
      await waitFor(() => {
        expect(sentTo(received)).toHaveLength(2)
      })
      expect(await again()).toBeEnabled()
      expect(screen.getByText(/may have changed/)).toBeInTheDocument()
      expect(document.body).not.toHaveTextContent(/nothing changed/i)
    },
  )

  test.each(['amount', 'reason', 'reason code', 'reference'])('another %s is another change under a new key', async (field) => {
    const received = serve({ [changeRoute]: [refusal(503, 'PAYOUT_LIMIT_NOT_CONFIRMED'), { body: byOnePerson }] })
    const user = renderApp(page)
    await fillIn(user)
    await user.click(change())
    await again()
    if (field === 'amount') await user.type(await amountField(), '{Backspace}1')
    if (field === 'reason') await user.type(reasonField(), '!')
    if (field === 'reason code') await user.selectOptions(screen.getByLabelText('Reason code for this change'), 'OTHER')
    if (field === 'reference') await user.type(screen.getByLabelText('Reference for this change'), 'CASE-7')

    expect(screen.queryByRole('button', { name: 'Send the same change again' })).not.toBeInTheDocument()
    expect(screen.getByText(/The change before may still have been made/)).toBeInTheDocument()
    await waitFor(() => {
      expect(change()).toBeEnabled()
    })
    await user.click(change())
    await screen.findByText(/The change is kept/)
    const [first, second] = sentTo(received)
    expect(second?.commandKey).not.toBe(first?.commandKey)
  })
})

describe('a refused change', () => {
  test.each([
    ['PAYOUT_LIMIT_ABOVE_ONE_PERSON', /above the most one person may set/],
    ['PAYOUT_LIMIT_ABOVE_THE_TOTAL', /above a total limit/],
    ['PAYOUT_LIMIT_NOT_CHANGED', /already has this limit/],
    ['PAYOUT_LIMIT_CHANGED_MEANWHILE', /Another change came first/],
    ['COMMAND_KEY_REUSED', /The next send is a new change/],
    ['A_CODE_OF_LATER', /Words of the service/],
  ])('%s says that nothing changed and why', async (code, why) => {
    serve({ [changeRoute]: refusal(409, code) })
    const user = renderApp(page)
    await fillIn(user)
    await user.click(change())
    const alert = await screen.findByRole('alert')
    expect(alert).toHaveTextContent('Nothing changed')
    expect(alert).toHaveTextContent(why)
    expect(screen.queryByRole('button', { name: 'Send the same change again' })).not.toBeInTheDocument()
    expect(await amountField()).toHaveValue('20000000')
  })

  test('after PAYOUT_LIMIT_CHANGED_MEANWHILE the limit is read again and the next change has a new key and what was read', async () => {
    const reread = heldReply()
    const received = serve({
      [readRoute]: [{ body: limit }, reread.reply],
      [changeRoute]: [refusal(409, 'PAYOUT_LIMIT_CHANGED_MEANWHILE'), { body: byOnePerson }],
    })
    const user = renderApp(page)
    await fillIn(user)
    await user.click(change())
    await screen.findByText(/Another change came first/)
    expect(change()).toBeDisabled()
    reread.release({ body: { ...limit, applied: 9_000_000, own: 9_000_000 } })
    await waitFor(() => {
      expect(screen.getByText('Before').nextElementSibling).toHaveTextContent('₩9,000,000, its own')
    })
    await user.click(change())
    await screen.findByText(/The change is kept/)
    const [first, second] = sentTo(received)
    expect(second).toMatchObject({ expectedMaximum: 9_000_000, maximum: 20_000_000 })
    expect(second?.commandKey).not.toBe(first?.commandKey)
  })

  test('a new change waits until the limit can be read again', async () => {
    serve({
      [readRoute]: [{ body: limit }, 'unreachable'],
      [changeRoute]: refusal(409, 'PAYOUT_LIMIT_CHANGED_MEANWHILE'),
    })
    const user = renderApp(page)
    await fillIn(user)
    await user.click(change())
    expect(await screen.findByText('Could not reach the server.')).toBeInTheDocument()
    expect(change()).toBeDisabled()
    expect(screen.getByText(/Read the limit again before/)).toBeInTheDocument()
  })
})

describe('a raise with a sign-in that is not of the last 5 minutes', () => {
  const keptKey = 'jaypay.settlement.payout-limit-change'
  const tenMinutes = 600_000
  const notFresh = refusal(403, 'FRESH_SIGN_IN_REQUIRED')
  const signInAgain = () => screen.findByRole('button', { name: 'Sign in again' })
  const sendThis = () => screen.findByRole('button', { name: 'Send this change' })
  const keptCommand = {
    commandKey: 'key-from-before-the-sign-in',
    merchantId: merchant,
    expectedMaximum: null,
    to: { maximum: 20_000_000 },
    reasonCode: 'SYSTEM_FAULT',
    reason: 'Sales of the new season',
    reference: 'CASE-7',
  }
  const sentBody = {
    commandKey: keptCommand.commandKey,
    merchantId: merchant,
    expectedMaximum: null,
    maximum: 20_000_000,
    reasonCode: 'SYSTEM_FAULT',
    reason: 'Sales of the new season',
    reference: 'CASE-7',
  }

  function keep(changed: object = {}) {
    sessionStorage.setItem(
      keptKey,
      JSON.stringify({ staff: 'jay', keptAt: Date.now(), doubt: null, command: keptCommand, seen: limit, ...changed }),
    )
  }

  const kept = () => JSON.parse(sessionStorage.getItem(keptKey) ?? 'null') as Record<string, unknown> | null

  async function readOnce(received: ReceivedRequest[]) {
    await waitFor(() => {
      expect(readsOf(received, readRoute)).toBeGreaterThan(0)
    })
    await screen.findByText('Largest batch now')
  }

  test('says that nothing changed, keeps what was entered and offers the sign-in without leaving by itself', async () => {
    const received = serve({ [changeRoute]: notFresh })
    const user = renderApp(page)
    await fillIn(user)
    await user.click(change())

    const alert = await screen.findByRole('alert')
    expect(alert).toHaveTextContent('Nothing changed')
    expect(alert).toHaveTextContent('was not sent to the ledger')
    expect(alert).toHaveTextContent('sign-in of the last 5 minutes')
    expect(await signInAgain()).toBeEnabled()
    expect(screen.queryByRole('button', { name: 'Change the limit' })).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Send the same change again' })).not.toBeInTheDocument()
    expect(await amountField()).toHaveValue('20000000')
    expect(reasonField()).toHaveValue('Sales of the new season')
    expect(sentTo(received)).toHaveLength(1)
    expect(leaveFor).not.toHaveBeenCalled()
    expect(kept()).toBeNull()
  })

  test('the sign-in asks Keycloak for the password with max_age=0 and keeps the change in the tab without a token', async () => {
    const received = serve({ [changeRoute]: notFresh })
    const user = renderApp(page)
    await fillIn(user)
    await user.type(screen.getByLabelText(/Reference/), 'CASE-7')
    await user.click(change())
    const before = Date.now()
    await user.click(await signInAgain())

    await waitFor(() => {
      expect(leaveFor).toHaveBeenCalledOnce()
    })
    const [url, departure] = vi.mocked(leaveFor).mock.lastCall ?? ['', '']
    const query = new URLSearchParams(url.split('?')[1])
    expect(url.split('?')[0]).toBe('/realms/staff/protocol/openid-connect/auth')
    expect(query.get('max_age')).toBe('0')
    expect(query.get('client_id')).toBe('jaypay-settlement-site')
    expect(departure).toBe('push')
    expect(JSON.parse(sessionStorage.getItem(pendingKey) ?? 'null')).toMatchObject({ returnTo: page })
    const [sent] = sentTo(received)
    const stored = kept()
    expect(stored).toEqual({
      staff: 'jay',
      keptAt: expect.any(Number) as number,
      doubt: null,
      command: {
        commandKey: sent?.commandKey,
        merchantId: merchant,
        expectedMaximum: null,
        to: { maximum: 20_000_000 },
        reasonCode: 'CUSTOMER_REQUEST',
        reason: 'Sales of the new season',
        reference: 'CASE-7',
      },
      seen: { applied: 1_000_000, own: null, default: 1_000_000, largestByOnePerson: 50_000_000, smallerTotal: 80_000_000, wait: null },
    })
    expect(stored?.keptAt).toBeGreaterThanOrEqual(before)
    expect(sessionStorage.getItem(keptKey)).not.toMatch(/token|eyJ|refresh-|verifier/i)
    expect(sentTo(received)).toHaveLength(1)
  })

  test('back from the sign-in the change is shown again and goes only when a person sends it, under the same key', async () => {
    keep()
    const received = serve({
      [readRoute]: { body: { ...limit, applied: 9_000_000, own: 9_000_000 } },
      [changeRoute]: { body: { ...byOnePerson, commandKey: keptCommand.commandKey } },
    })
    const user = renderApp(page)

    expect(await amountField()).toHaveValue('20000000')
    expect(reasonField()).toHaveValue('Sales of the new season')
    expect(screen.getByLabelText(/Reference/)).toHaveValue('CASE-7')
    expect(screen.getByLabelText('Reason code for this change')).toHaveValue('SYSTEM_FAULT')
    expect(screen.getByText('Before').nextElementSibling).toHaveTextContent('₩1,000,000, the default')
    const notice = await screen.findByText(/back from the sign-in/)
    expect(notice).toHaveTextContent('Nothing was sent by itself')
    await readOnce(received)
    expect(sentTo(received)).toHaveLength(0)
    expect(kept()).not.toBeNull()
    expect(screen.queryByRole('button', { name: 'Change the limit' })).not.toBeInTheDocument()

    await user.click(await sendThis())
    expect(await screen.findByText(/The change is kept/)).toBeInTheDocument()
    expect(sentTo(received)).toEqual([sentBody])
    expect(kept()).toBeNull()
  })

  test('a change back to the default comes back as one', async () => {
    keep({ command: { ...keptCommand, expectedMaximum: 7_000_000, to: { toDefault: true } }, seen: ownLimit })
    const received = serve({ [readRoute]: { body: ownLimit }, [changeRoute]: { body: byOnePerson } })
    const user = renderApp(page)

    expect(await screen.findByLabelText(/Back to the default/)).toBeChecked()
    await user.click(await sendThis())
    await screen.findByText(/The change is kept/)
    expect(sentTo(received)).toEqual([{ ...sentBody, maximum: undefined, expectedMaximum: 7_000_000, toDefault: true }])
  })

  test('what was kept up to 10 minutes ago comes back, and what is older is removed', async () => {
    keep({ keptAt: Date.now() - tenMinutes + 5_000 })
    serve({})
    renderApp(page)
    expect(await sendThis()).toBeEnabled()
    cleanup()

    keep({ keptAt: Date.now() - tenMinutes - 1 })
    const received = serve({})
    renderApp(page)
    expect(await amountField()).toHaveValue('')
    await readOnce(received)
    expect(change()).toBeDisabled()
    expect(screen.queryByText(/back from the sign-in/)).not.toBeInTheDocument()
    await waitFor(() => {
      expect(kept()).toBeNull()
    })
    expect(sentTo(received)).toHaveLength(0)
  })

  test.each<[string, () => void]>([
    ['what another person kept', () => { keep({ staff: 'kim' }) }],
    ['what is dated after now', () => { keep({ keptAt: Date.now() + 60_000 }) }],
    ['what cannot be read', () => { sessionStorage.setItem(keptKey, '{"staff":"jay"') }],
    ['what has a field too many in its change', () => { keep({ command: { ...keptCommand, to: { maximum: 20_000_000, toDefault: true } } }) }],
  ])('%s is removed and not shown', async (_, plant) => {
    plant()
    const received = serve({})
    renderApp(page)
    expect(await amountField()).toHaveValue('')
    expect(reasonField()).toHaveValue('')
    await readOnce(received)
    await waitFor(() => {
      expect(kept()).toBeNull()
    })
    expect(document.body).not.toHaveTextContent(keptCommand.commandKey)
    expect(sentTo(received)).toHaveLength(0)
  })

  test('what was kept for another merchant is neither shown nor removed here', async () => {
    keep({ command: { ...keptCommand, merchantId: '1009002' } })
    const received = serve({})
    renderApp(page)
    expect(await amountField()).toHaveValue('')
    await readOnce(received)
    expect(change()).toBeDisabled()
    expect(kept()).not.toBeNull()
  })

  test('an edit after the return makes a new change and removes what was kept', async () => {
    keep({ command: { ...keptCommand, to: { maximum: 2_000_000 } } })
    const received = serve({ [changeRoute]: { body: byOnePerson } })
    const user = renderApp(page)
    await sendThis()
    await user.type(await amountField(), '0')
    expect(kept()).toBeNull()
    await user.click(change())
    await screen.findByText(/The change is kept/)
    expect(sentTo(received)).toHaveLength(1)
    expect(sentTo(received)[0]).toMatchObject({ maximum: 20_000_000, expectedMaximum: null })
    expect(sentTo(received)[0]?.commandKey).not.toBe(keptCommand.commandKey)
  })

  test('a sign-in that took too long is asked once more, and the change is kept again only for the next sign-in', async () => {
    keep()
    const received = serve({ [changeRoute]: notFresh })
    const user = renderApp(page)
    await user.click(await sendThis())
    expect(await screen.findByRole('alert')).toHaveTextContent('Nothing changed')
    expect(kept()).toBeNull()
    await user.click(await signInAgain())
    await waitFor(() => {
      expect(kept()).toMatchObject({ command: keptCommand, doubt: null })
    })
    expect(sentTo(received)).toEqual([sentBody])
  })

  test('a change that may have been made stays so, through the refusal, the sign-in and the return', async () => {
    const received = serve({ [changeRoute]: [refusal(503, 'PAYOUT_LIMIT_NOT_CONFIRMED'), notFresh] })
    const user = renderApp(page)
    await fillIn(user)
    await user.click(change())
    await user.click(await again())

    const alert = await screen.findByText(/was not sent to the ledger/)
    const key = String(sentTo(received)[0]?.commandKey)
    expect(alert).toHaveTextContent('may have changed')
    expect(alert).toHaveTextContent(key)
    expect(document.body).not.toHaveTextContent(/nothing changed|not changed/i)
    await user.click(await signInAgain())
    await waitFor(() => {
      expect(kept()).toMatchObject({ doubt: 'MAY_HAVE_CHANGED', command: { commandKey: key } })
    })
    cleanup()

    const again2 = serve({ [changeRoute]: { body: { ...byOnePerson, commandKey: key } } })
    const back = renderApp(page)
    const notice = await screen.findByText(/back from the sign-in/)
    expect(notice).toHaveTextContent('may have changed')
    expect(notice).toHaveTextContent(key)
    expect(document.body).not.toHaveTextContent(/nothing changed|not changed/i)
    await back.click(await sendThis())
    await screen.findByText(/The change is kept/)
    expect(sentTo(again2)[0]).toEqual(sentTo(received)[0])
  })

  test('a change that may have been made and was kept too long leaves its key to look for', async () => {
    keep({ doubt: 'MAY_HAVE_CHANGED', keptAt: Date.now() - tenMinutes - 1 })
    const received = serve({})
    renderApp(page)
    const notice = await screen.findByText(/may still have been made/)
    expect(notice).toHaveTextContent(keptCommand.commandKey)
    expect(await amountField()).toHaveValue('')
    await waitFor(() => {
      expect(kept()).toBeNull()
    })
    expect(sentTo(received)).toHaveLength(0)
  })
})

describe('the changes', () => {
  test('a change by one person names the staff member, and one by two people who asked and who approved', async () => {
    serve({ [changesRoute]: { body: { changes: [byOnePerson, { ...byTwoLogins, merchantId: merchant }], nextBefore: null } } })
    renderApp(page)
    const table = within(await screen.findByRole('table', { name: 'Changes of this merchant' }))
    const [, one, two] = table.getAllByRole('row')
    expect(one).toHaveTextContent('manager-kim')
    expect(one).toHaveTextContent('Default, ₩1,000,000')
    expect(one).toHaveTextContent('₩20,000,000')
    expect(one).toHaveTextContent('Customer request')
    expect(one).toHaveTextContent('CASE-7')
    expect(one).toHaveTextContent('key-3')
    expect(two).toHaveTextContent('Asked by asker_lee, approved by approver_park')
    expect(two).toHaveTextContent('₩5,000,000')
    expect(two).toHaveTextContent('₩60,000,000')
  })

  test('the recent changes are those of every merchant, and lead a manager to one of them', async () => {
    serve({
      [recentRoute]: { body: { changes: [byOnePerson, byTwoLogins], nextBefore: null } },
      [`GET ${path}?merchantId=1009002`]: { body: { ...limit, merchantId: '1009002' } },
      [`GET ${path}/changes?size=50&merchantId=1009002`]: noChanges,
    })
    const user = renderApp('/payout-limits')
    await user.click(await screen.findByRole('button', { name: 'Recent changes' }))
    const table = within(await screen.findByRole('table', { name: 'Recent changes of every merchant' }))
    expect(table.getByText('manager-kim')).toBeInTheDocument()
    await user.click(table.getByRole('link', { name: '1009002' }))
    expect(await screen.findByRole('region', { name: 'Limit of merchant 1009002' })).toBeInTheDocument()
  })

  test('a viewer sees masked merchants without a link', async () => {
    serve({ [recentRoute]: { body: { changes: [{ ...byOnePerson, merchantId: '10••••01' }], nextBefore: null } } }, 'settlement-viewer')
    renderApp('/payout-limits?show=changes')
    expect(await screen.findByText('10••••01')).toBeInTheDocument()
    expect(screen.queryByRole('link', { name: '10••••01' })).not.toBeInTheDocument()
  })

  test('pages by the mark of the service', async () => {
    const received = serve({
      [recentRoute]: { body: { changes: [byOnePerson], nextBefore: 'mark-1' } },
      [`${recentRoute}&before=mark-1`]: { body: { changes: [byTwoLogins], nextBefore: null } },
    })
    const user = renderApp('/payout-limits?show=changes')
    await screen.findByText('manager-kim')
    await user.click(screen.getByRole('button', { name: 'Older' }))
    expect(await screen.findByText(/asker_lee/)).toBeInTheDocument()
    expect(readsOf(received, `${recentRoute}&before=mark-1`)).toBe(1)
  })

  test('has no export', async () => {
    serve({})
    renderApp(page)
    await region(`Limit of merchant ${merchant}`)
    expect(screen.queryByText(/export/i, { selector: 'summary' })).not.toBeInTheDocument()
  })
})
