import { StatusBadge } from '@jaypay/ui/StatusBadge'
import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { readForm } from '@jaypay/ui/form'
import { keepPreviousData, useQuery } from '@tanstack/react-query'
import { Link, useNavigate, useSearchParams } from 'react-router'
import { findMemberships } from '../api/membership'
import { Pager, PastLastPage } from '@jaypay/ui/Pager'
import { pageOf } from '@jaypay/ui/pages'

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
        <PastLastPage page={page} total={members.data.total} onOpen={open} />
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
                    <StatusBadge tone={member.valid ? 'ok' : 'off'}>{member.valid ? 'Active' : 'Inactive'}</StatusBadge>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
          <Pager page={page} total={members.data.total} busy={members.isFetching} onOpen={open} />
        </>
      ) : null}
    </>
  )
}
