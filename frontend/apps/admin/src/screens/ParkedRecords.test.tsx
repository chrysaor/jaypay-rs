import { fakeRoutes, jsonBody } from '@jaypay/api/testing'
import { chooseTimeZone } from '@jaypay/ui/timeZone'
import { screen, within } from '@testing-library/react'
import { afterEach, describe, expect, test } from 'vitest'
import { region, renderApp, signedInAs } from '../test/render'

const moneyRoute = 'GET /api/money-query/money/query/parked-records?size=50'
const flowRoute = 'GET /api/event-flow/flows/parked-records?size=50'
const nothing = { body: { records: [], nextAfter: null, total: 0 } }
const oneParked = {
  nextAfter: null,
  total: 1,
  records: [
    {
      topic: 'jaypay.wallet.recharged',
      partition: 2,
      offset: 41,
      value: 'not json',
      error: 'The record is not JSON of a recharge',
      tries: 1,
      parkedAt: '2026-12-08T01:00:15.000Z',
    },
  ],
}
const place = '/api/money-query/money/query/parked-records/jaypay.wallet.recharged/2/41'
const ended = { topic: 'jaypay.wallet.recharged', partition: 2, offset: 41, endedBy: 'kim' }

afterEach(() => {
  chooseTimeZone('UTC')
})

describe('parked records', () => {
  test('are shown in UTC, and in the time zone a person chooses without losing what they typed', async () => {
    fakeRoutes({ ...signedInAs(), [moneyRoute]: { body: oneParked }, [flowRoute]: nothing })
    const user = renderApp('/parked-records')

    expect(await screen.findByText(/^Dec 8, 2026, 1:00\sAM UTC$/)).toBeInTheDocument()
    const reason = screen.getByLabelText('Reason for record jaypay.wallet.recharged/2/41')
    await user.type(reason, 'The sender was fixed')
    await user.selectOptions(screen.getByLabelText('Times in'), 'America/New_York')

    expect(screen.getByText(/^Dec 7, 2026, 8:00\sPM America\/New_York$/)).toBeInTheDocument()
    expect(reason).toHaveValue('The sender was fixed')
  })

  test('says for each reader that nothing is parked', async () => {
    fakeRoutes({ ...signedInAs(), [moneyRoute]: nothing, [flowRoute]: nothing })
    renderApp('/parked-records')

    expect(await screen.findByText('No record of money-query-service is parked.')).toBeInTheDocument()
    expect(await screen.findByText('No record of event-flow-service is parked.')).toBeInTheDocument()
  })

  test('a viewer reads a parked record and gets no action', async () => {
    fakeRoutes({ ...signedInAs('VIEWER'), [moneyRoute]: { body: oneParked }, [flowRoute]: nothing })
    renderApp('/parked-records')

    const money = await region('money-query-service')
    expect(await money.findByRole('status')).toHaveTextContent('1 records of money-query-service are parked')
    expect(money.getByText('not json')).toBeInTheDocument()
    expect(money.getByText('The record is not JSON of a recharge')).toBeInTheDocument()
    expect(money.getByText('41')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Process again' })).not.toBeInTheDocument()
  })

  test('an operator has a parked record processed again with a reason and its evidence', async () => {
    const requests = fakeRoutes({
      ...signedInAs(),
      [moneyRoute]: { body: oneParked },
      [flowRoute]: nothing,
      [`POST ${place}/process-again`]: { body: { ...ended, endedHow: 'PROCESSED' } },
    })
    const user = renderApp('/parked-records')

    const again = await screen.findByRole('button', { name: 'Process again' })
    expect(again).toBeDisabled()
    await user.type(screen.getByLabelText('Reason for record jaypay.wallet.recharged/2/41'), 'The sender was fixed')
    await user.type(screen.getByLabelText('Evidence for record jaypay.wallet.recharged/2/41'), 'TICKET-7')
    await user.click(again)

    await screen.findByRole('status')
    const sent = requests.find((r) => r.url.endsWith('/process-again'))
    expect(jsonBody(sent)).toEqual({ reasonCode: 'OTHER', reason: 'The sender was fixed', reference: 'TICKET-7' })
  })

  test('an operator closes a parked record, and a record still refused shows why', async () => {
    const requests = fakeRoutes({
      ...signedInAs(),
      [moneyRoute]: { body: oneParked },
      [flowRoute]: nothing,
      [`POST ${place}/process-again`]: { status: 409, body: { error: 'RECORD_STILL_REFUSED', message: 'The handler still refuses the record' } },
      [`POST ${place}/close`]: { body: { ...ended, endedHow: 'CLOSED' } },
    })
    const user = renderApp('/parked-records')

    await user.type(await screen.findByLabelText('Reason for record jaypay.wallet.recharged/2/41'), 'Not a recharge')
    await user.click(screen.getByRole('button', { name: 'Process again' }))
    expect(await screen.findByRole('alert')).toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: 'Close without processing' }))

    await screen.findByRole('status')
    const sent = requests.find((r) => r.url.endsWith('/close'))
    expect(jsonBody(sent)).toEqual({ reasonCode: 'OTHER', reason: 'Not a recharge' })
  })

  test('each reader pages its parked records oldest first with its own mark', async () => {
    const later = { ...oneParked.records[0], offset: 42 }
    const requests = fakeRoutes({
      ...signedInAs(),
      [moneyRoute]: { body: { ...oneParked, nextAfter: 'mark-41', total: 2 } },
      [`${moneyRoute}&after=mark-41`]: { body: { records: [later], nextAfter: null, total: 2 } },
      [flowRoute]: nothing,
    })
    const user = renderApp('/parked-records')

    const pages = await screen.findByRole('navigation', { name: 'Pages of the records money-query-service parked' })
    expect(screen.getByText(/2 records of money-query-service are parked/)).toBeInTheDocument()
    await user.click(within(pages).getByRole('button', { name: 'Next' }))

    expect(await screen.findByRole('cell', { name: '42' })).toBeInTheDocument()
    expect(screen.queryByRole('cell', { name: '41' })).not.toBeInTheDocument()
    expect(within(pages).getByRole('button', { name: 'Next' })).toBeDisabled()
    expect(screen.queryByRole('navigation', { name: 'Pages of the records event-flow-service parked' })).not.toBeInTheDocument()
    await user.click(within(pages).getByRole('button', { name: 'Oldest' }))

    expect(await screen.findByRole('cell', { name: '41' })).toBeInTheDocument()
    expect(requests.map((r) => r.url)).toContain('/api/money-query/money/query/parked-records?size=50&after=mark-41')
  })
})
