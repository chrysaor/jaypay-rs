import { fakeRoutes, heldReply, type ReceivedRequest } from '@jaypay/api/testing'
import { screen, within } from '@testing-library/react'
import { describe, expect, test } from 'vitest'
import { member, renderApp, signedInAs } from '../test/render'

const listed = { membershipId: '1', name: 'Hong Gildong', corp: false, valid: true }
const corporate = { membershipId: '2', name: 'Jaypay Corp', corp: true, valid: false }

function list(members: object[], page = 0, total = members.length) {
  return { body: { members, page, size: 20, total } }
}

function listRoute(query: string) {
  return `GET /api/membership/memberships?${query}`
}

function lists(requests: ReceivedRequest[]) {
  return requests.filter((r) => r.url.startsWith('/api/membership/')).map((r) => r.url)
}

function rows() {
  return screen.getAllByRole('row').slice(1)
}

describe('the member list', () => {
  test('opens on the newest members with their ID, name, type and state, and no email or address', async () => {
    const requests = fakeRoutes({ ...signedInAs('VIEWER'), [listRoute('page=0&size=20')]: list([corporate, listed]) })
    renderApp('/members')

    const row = within(await screen.findByRole('row', { name: /Jaypay Corp/ }))
    expect(row.getByText('Corporate')).toBeInTheDocument()
    expect(row.getByText('Inactive')).toBeInTheDocument()
    expect(row.getByRole('link', { name: '2' })).toHaveAttribute('href', '/members/2')
    const personal = within(screen.getByRole('row', { name: /Hong Gildong/ }))
    expect(personal.getByText('Personal')).toBeInTheDocument()
    expect(personal.getByText('Active')).toBeInTheDocument()
    expect(rows()).toHaveLength(2)
    expect(screen.getAllByRole('columnheader').map((header) => header.textContent)).toEqual(['ID', 'Name', 'Type', 'Status'])
    expect(screen.getByText('2 members')).toBeInTheDocument()
    expect(lists(requests)).toEqual(['/api/membership/memberships?page=0&size=20'])
  })

  test('a search by name or member ID asks the service and keeps the search in the address', async () => {
    const requests = fakeRoutes({
      ...signedInAs(),
      [listRoute('page=0&size=20')]: list([corporate, listed]),
      [listRoute('search=Hong+Gil&page=0&size=20')]: list([listed]),
    })
    const user = renderApp('/members')

    await user.type(await screen.findByLabelText('Name or member ID'), 'Hong Gil')
    await user.click(screen.getByRole('button', { name: 'Search' }))

    await screen.findByText('1 member')
    expect(rows()).toHaveLength(1)
    expect(lists(requests)).toEqual([
      '/api/membership/memberships?page=0&size=20',
      '/api/membership/memberships?search=Hong+Gil&page=0&size=20',
    ])
  })

  test('a search link opens with its results', async () => {
    fakeRoutes({ ...signedInAs(), [listRoute('search=Jaypay&page=0&size=20')]: list([corporate]) })
    renderApp('/members?q=Jaypay')

    expect(await screen.findByRole('row', { name: /Jaypay Corp/ })).toBeInTheDocument()
    expect(screen.getByLabelText('Name or member ID')).toHaveValue('Jaypay')
  })

  test('the pages move forward and back, and stop at the first and the last', async () => {
    const second = { ...listed, membershipId: '21', name: 'Kim Minji' }
    const requests = fakeRoutes({
      ...signedInAs(),
      [listRoute('search=Kim&page=0&size=20')]: list([listed], 0, 25),
      [listRoute('search=Kim&page=1&size=20')]: list([second], 1, 25),
    })
    const user = renderApp('/members?q=Kim')

    const pages = within(await screen.findByRole('navigation', { name: 'Pages' }))
    expect(await pages.findByText('Page 1 of 2')).toBeInTheDocument()
    expect(pages.getByRole('button', { name: 'Previous' })).toBeDisabled()

    await user.click(pages.getByRole('button', { name: 'Next' }))

    expect(await screen.findByRole('row', { name: /Kim Minji/ })).toBeInTheDocument()
    expect(pages.getByText('Page 2 of 2')).toBeInTheDocument()
    expect(pages.getByRole('button', { name: 'Next' })).toBeDisabled()
    expect(screen.getByText('25 members')).toBeInTheDocument()

    await user.click(pages.getByRole('button', { name: 'Previous' }))

    expect(await screen.findByRole('row', { name: /Hong Gildong/ })).toBeInTheDocument()
    expect(pages.getByText('Page 1 of 2')).toBeInTheDocument()
    expect(lists(requests).slice(0, 2)).toEqual([
      '/api/membership/memberships?search=Kim&page=0&size=20',
      '/api/membership/memberships?search=Kim&page=1&size=20',
    ])
  })

  test('a click on a row opens the member', async () => {
    fakeRoutes({
      ...signedInAs('VIEWER'),
      [listRoute('page=0&size=20')]: list([listed]),
      'GET /api/membership/memberships/1': { body: member },
    })
    const user = renderApp('/members')

    await user.click(await screen.findByText('Hong Gildong'))

    expect(await screen.findByRole('heading', { name: 'Member #1' })).toBeInTheDocument()
  })

  test('a search with no members says so', async () => {
    fakeRoutes({ ...signedInAs(), [listRoute('search=Nobody&page=0&size=20')]: list([]) })
    renderApp('/members?q=Nobody')

    expect(await screen.findByText('No member matches this search.')).toBeInTheDocument()
    expect(screen.queryByRole('navigation', { name: 'Pages' })).not.toBeInTheDocument()
  })

  test('says that the list is loading until it arrives', async () => {
    const answer = heldReply()
    fakeRoutes({ ...signedInAs(), [listRoute('page=0&size=20')]: answer.reply })
    renderApp('/members')

    expect(await screen.findByText('Loading...')).toBeInTheDocument()

    answer.release(list([listed]))

    expect(await screen.findByRole('row', { name: /Hong Gildong/ })).toBeInTheDocument()
    expect(screen.queryByText('Loading...')).not.toBeInTheDocument()
  })

  test('a page past the last says so and leads to the last page', async () => {
    const second = { ...listed, membershipId: '21', name: 'Kim Minji' }
    fakeRoutes({
      ...signedInAs(),
      [listRoute('page=4&size=20')]: list([], 4, 25),
      [listRoute('page=1&size=20')]: list([second], 1, 25),
    })
    const user = renderApp('/members?page=5')

    expect(await screen.findByText(/There is no page 5\. The list ends at page 2\./)).toBeInTheDocument()
    expect(screen.queryByText('No member has signed up yet.')).not.toBeInTheDocument()

    await user.click(screen.getByRole('button', { name: 'Go to page 2' }))

    expect(await screen.findByRole('row', { name: /Kim Minji/ })).toBeInTheDocument()
    expect(screen.getByText('Page 2 of 2')).toBeInTheDocument()
  })

  test('a list that fails shows the server error', async () => {
    fakeRoutes({ ...signedInAs(), [listRoute('page=0&size=20')]: { status: 500 } })
    renderApp('/members')

    expect(await screen.findByRole('alert')).toHaveTextContent('HTTP 500')
  })
})
