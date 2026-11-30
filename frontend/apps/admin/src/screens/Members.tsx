import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { readForm } from '@jaypay/ui/form'
import { keepPreviousData, useQuery } from '@tanstack/react-query'
import { Link, useNavigate, useSearchParams } from 'react-router'
import { findMemberships, pageSize } from '../api/membership'

function pageOf(value: string | null) {
  const page = Number(value)
  return Number.isInteger(page) && page > 1 ? page : 1
}

function count(total: number) {
  return `${String(total)} ${total === 1 ? 'member' : 'members'}`
}

export function Members() {
  const [params, setParams] = useSearchParams()
  const navigate = useNavigate()
  const q = params.get('q') ?? ''
  const page = pageOf(params.get('page'))
  const members = useQuery({
    queryKey: ['members', q, page],
    queryFn: () => findMemberships(q, page - 1),
    placeholderData: keepPreviousData,
  })
  const pages = Math.max(1, Math.ceil((members.data?.total ?? 0) / pageSize))
  const open = (nextPage: number) => {
    setParams({ ...(q ? { q } : {}), ...(nextPage > 1 ? { page: String(nextPage) } : {}) })
  }
  return (
    <>
      <h1>Members</h1>
      <p className="summary">Every member of the customer site, newest first. Open a member to see the wallet, the bank account and the history.</p>
      <form
        className="toolbar"
        onSubmit={(event) => {
          const search = readForm(event).text('q')
          setParams(search ? { q: search } : {})
        }}
      >
        <label className="grow">
          Name or member ID
          <input name="q" defaultValue={q} key={q} />
        </label>
        <button className="primary" disabled={members.isFetching}>
          Search
        </button>
      </form>
      {members.isPending ? <p className="muted">Loading...</p> : null}
      <ErrorNotice error={members.error} />
      {members.data?.total === 0 ? (
        <p className="empty">{q ? 'No member matches this search.' : 'No member has signed up yet.'}</p>
      ) : null}
      {members.data && members.data.total > 0 && members.data.members.length === 0 ? (
        <p className="empty">
          There is no page {page}. The list ends at page {pages}.{' '}
          <button
            type="button"
            className="link-button"
            onClick={() => {
              open(pages)
            }}
          >
            Go to page {pages}
          </button>
        </p>
      ) : null}
      {members.data?.members.length ? (
        <>
          <p className="summary">{count(members.data.total)}</p>
          <table>
            <thead>
              <tr>
                <th>ID</th>
                <th>Name</th>
                <th>Type</th>
                <th>Status</th>
              </tr>
            </thead>
            <tbody>
              {members.data.members.map((member) => (
                <tr
                  key={member.membershipId}
                  className="clickable"
                  onClick={() => {
                    void navigate(`/members/${member.membershipId}`)
                  }}
                >
                  <td>
                    <Link
                      to={`/members/${member.membershipId}`}
                      onClick={(event) => {
                        event.stopPropagation()
                      }}
                    >
                      {member.membershipId}
                    </Link>
                  </td>
                  <td>{member.name}</td>
                  <td>{member.corp ? 'Corporate' : 'Personal'}</td>
                  <td>
                    <span className={member.valid ? 'badge badge-ok' : 'badge badge-off'}>{member.valid ? 'Active' : 'Inactive'}</span>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
          <nav className="pager" aria-label="Pages">
            <button
              type="button"
              disabled={page <= 1 || members.isFetching}
              onClick={() => {
                open(page - 1)
              }}
            >
              Previous
            </button>
            <span>
              Page {page} of {pages}
            </span>
            <button
              type="button"
              disabled={page >= pages || members.isFetching}
              onClick={() => {
                open(page + 1)
              }}
            >
              Next
            </button>
          </nav>
        </>
      ) : null}
    </>
  )
}
