import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { Sending } from '@jaypay/ui/Sending'
import { formatDateTime } from '@jaypay/ui/format'
import { QueuePager } from '@jaypay/ui/QueuePager'
import { useQueueMark } from '@jaypay/ui/queueMark'
import { keepPreviousData, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useState } from 'react'
import {
  actOnLateWork,
  findLateDeadlines,
  findLateMessages,
  findSetAside,
  type LateDeadline,
  type LateWorkAction,
} from '../api/lateWork'
import { reasonCodes, type ReasonCode } from '../api/remittanceReview'
import { useAccess } from '../permissions'
import { sections } from './waiting'

const notice = 'wallet-recharged'
const calls = ['check-membership', 'check-registered-bank-account', 'request-firm-banking', 'rollback-firm-banking']

function times(attempts: number) {
  return `${String(attempts)} ${attempts === 1 ? 'time' : 'times'}`
}

function waiting(total: number, what: string) {
  return `${String(total)} ${what}${total === 1 ? '' : 's'}, the oldest first.`
}

function tried(deadline: LateDeadline) {
  if (deadline.failed) return `${times(deadline.attempts)}, stopped`
  return deadline.attempts === 0 ? 'Not yet' : `${times(deadline.attempts)}, tried again`
}

type ActProps = { work: LateWorkAction['work']; subject: string; button: string; onDone: () => void }

function Act({ work, subject, button, onDone }: ActProps) {
  const queryClient = useQueryClient()
  const [reasonCode, setReasonCode] = useState<ReasonCode>('SYSTEM_FAULT')
  const [reason, setReason] = useState('')
  const [reference, setReference] = useState('')
  const act = useMutation({
    mutationFn: actOnLateWork,
    onSuccess: () => {
      setReason('')
      setReference('')
      onDone()
      void queryClient.invalidateQueries({ queryKey: ['late-work'] })
      void queryClient.invalidateQueries({ queryKey: ['reviews'] })
    },
  })
  return (
    <div className="stack">
      <label>
        Reason code for {subject}
        <select
          value={reasonCode}
          onChange={(event) => {
            setReasonCode(event.target.value as ReasonCode)
          }}
        >
          {Object.entries(reasonCodes).map(([code, label]) => (
            <option key={code} value={code}>
              {label}
            </option>
          ))}
        </select>
      </label>
      <label>
        Reason for {subject}
        <input
          value={reason}
          maxLength={1000}
          onChange={(event) => {
            setReason(event.target.value)
          }}
        />
      </label>
      <label>
        Reference for {subject}
        <input
          value={reference}
          maxLength={200}
          onChange={(event) => {
            setReference(event.target.value)
          }}
        />
      </label>
      <div className="toolbar">
        <button
          type="button"
          disabled={act.isPending || reason.trim() === ''}
          onClick={() => {
            act.mutate({ work, reasonCode, reason: reason.trim(), reference: reference.trim() })
          }}
        >
          {button}
        </button>
      </div>
      <Sending pending={act.isPending} />
      <ErrorNotice error={act.error} />
    </div>
  )
}

export function LateWork() {
  const { editMembers } = useAccess()
  const [done, setDone] = useState('')
  const deadlinesMark = useQueueMark('deadlinesAfter')
  const messagesMark = useQueueMark('messagesAfter')
  const setAsideMark = useQueueMark('setAsideAfter')
  const lateDeadlines = useQuery({
    queryKey: ['late-work', 'deadlines', deadlinesMark.after],
    queryFn: () => findLateDeadlines(deadlinesMark.after),
    placeholderData: keepPreviousData,
  })
  const lateMessages = useQuery({
    queryKey: ['late-work', 'messages', messagesMark.after],
    queryFn: () => findLateMessages(messagesMark.after),
    placeholderData: keepPreviousData,
  })
  const setAsideQueue = useQuery({
    queryKey: ['late-work', 'set-aside', setAsideMark.after],
    queryFn: () => findSetAside(setAsideMark.after),
    placeholderData: keepPreviousData,
  })
  const deadlines = lateDeadlines.data?.deadlines ?? []
  const messages = lateMessages.data?.messages ?? []
  const setAside = setAsideQueue.data?.setAside ?? []
  return (
    <section aria-labelledby={sections.lateWork}>
      <h2 id={sections.lateWork}>Top-ups that wait</h2>
      <p className="summary">
        Work of the top-up saga that is more than a minute late, the oldest first and 50 of each list to a page, and
        every deadline that stopped. A deadline ends a top-up that got no answer, or asks the bank again about a rollback. It
        is tried 10 times and then stops: once the reason in its last error is gone, run it again. A message is a call
        to membership-service or banking-service, or a credited top-up on its way to Kafka. A message is tried again
        without an end and holds back the later messages of its top-up. A call that can never be sent can be
        cancelled, and the deadline of the top-up then fails the top-up and takes the charge back. A credited top-up
        that Kafka never takes can be set aside, so that the later top-ups of its member are told, and sent again once
        the reason is gone: it then reaches Kafka after them, with the id it was first published with. Every action is
        recorded with its reason code, reason and reference, and the record is never changed.
      </p>
      {done === '' ? null : (
        <p className="notice notice-success" role="status">
          {done}
        </p>
      )}
      <h3>Late deadlines</h3>
      <ErrorNotice error={lateDeadlines.error} />
      {lateDeadlines.data && lateDeadlines.data.total > 0 ? (
        <p>{waiting(lateDeadlines.data.total, 'late deadline')}</p>
      ) : null}
      {lateDeadlines.data && deadlines.length === 0 ? <p className="empty">No deadline of a top-up is late.</p> : null}
      {deadlines.length > 0 ? (
        <table>
          <thead>
            <tr>
              <th>Top-up</th>
              <th>Kind</th>
              <th>Due since</th>
              <th>Run</th>
              <th>Last error</th>
              {editMembers ? <th>Action</th> : null}
            </tr>
          </thead>
          <tbody>
            {deadlines.map((deadline) => (
              <tr key={deadline.deadlineId}>
                <td>{deadline.requestId ?? `Not known, deadline ${deadline.deadlineId}`}</td>
                <td>{deadline.kind}</td>
                <td>{formatDateTime(deadline.dueAt)}</td>
                <td>{tried(deadline)}</td>
                <td>{deadline.lastError ?? 'None'}</td>
                {editMembers ? (
                  <td>
                    {deadline.failed ? (
                      <Act
                        work={{ deadlineId: deadline.deadlineId }}
                        subject={`the deadline of ${deadline.requestId ?? deadline.deadlineId}`}
                        button="Run again"
                        onDone={() => {
                          setDone(
                            `The deadline of ${deadline.requestId ?? deadline.deadlineId} runs again with all its attempts.`,
                          )
                        }}
                      />
                    ) : (
                      'None while it is tried'
                    )}
                  </td>
                ) : null}
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
      <QueuePager
        mark={deadlinesMark}
        nextAfter={lateDeadlines.data?.nextAfter}
        busy={lateDeadlines.isFetching}
        label="Pages of the late deadlines"
      />
      <h3>Waiting messages</h3>
      <ErrorNotice error={lateMessages.error} />
      {lateMessages.data && lateMessages.data.total > 0 ? (
        <p>{waiting(lateMessages.data.total, 'waiting message')}</p>
      ) : null}
      {lateMessages.data && messages.length === 0 ? <p className="empty">No message of a top-up waits.</p> : null}
      {messages.length > 0 ? (
        <table>
          <thead>
            <tr>
              <th>Top-up</th>
              <th>Kind</th>
              <th>Waiting since</th>
              <th>Sent</th>
              <th>Last error</th>
              {editMembers ? <th>Action</th> : null}
            </tr>
          </thead>
          <tbody>
            {messages.map((message) => (
              <tr key={message.messageId}>
                <td>{message.requestId ?? `Not known, message ${message.messageId}`}</td>
                <td>{message.kind}</td>
                <td>{formatDateTime(message.publishedAt)}</td>
                <td>{message.attempts === 0 ? 'Not yet' : times(message.attempts)}</td>
                <td>{message.lastError ?? 'None'}</td>
                {editMembers ? (
                  <td>
                    {calls.includes(message.kind) ? (
                      <Act
                        work={{ messageId: message.messageId }}
                        subject={`${message.kind} of ${message.requestId ?? message.messageId}`}
                        button="Cancel the call"
                        onDone={() => {
                          setDone(
                            `${message.kind} of ${message.requestId ?? message.messageId} is cancelled. The deadline of the top-up ends it.`,
                          )
                        }}
                      />
                    ) : message.kind === notice ? (
                      <Act
                        work={{ noticeId: message.messageId }}
                        subject={`${message.kind} of ${message.requestId ?? message.messageId}`}
                        button="Set aside"
                        onDone={() => {
                          setDone(
                            `${message.kind} of ${message.requestId ?? message.messageId} is set aside. Send it again once Kafka takes it.`,
                          )
                        }}
                      />
                    ) : (
                      'None'
                    )}
                  </td>
                ) : null}
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
      <QueuePager
        mark={messagesMark}
        nextAfter={lateMessages.data?.nextAfter}
        busy={lateMessages.isFetching}
        label="Pages of the waiting messages"
      />
      <h3>Set aside</h3>
      <ErrorNotice error={setAsideQueue.error} />
      {setAsideQueue.data && setAsideQueue.data.total > 0 ? (
        <p>{waiting(setAsideQueue.data.total, 'set aside top-up')}</p>
      ) : null}
      {setAsideQueue.data && setAside.length === 0 ? <p className="empty">No credited top-up is set aside.</p> : null}
      {setAside.length > 0 ? (
        <table>
          <thead>
            <tr>
              <th>Top-up</th>
              <th>Member</th>
              <th>Set aside since</th>
              <th>Sent before</th>
              <th>Last error</th>
              {editMembers ? <th>Action</th> : null}
            </tr>
          </thead>
          <tbody>
            {setAside.map((message) => (
              <tr key={message.messageId}>
                <td>{message.requestId}</td>
                <td>{message.membershipId}</td>
                <td>{formatDateTime(message.setAsideAt)}</td>
                <td>{message.attempts === 0 ? 'Not yet' : times(message.attempts)}</td>
                <td>{message.lastError ?? 'None'}</td>
                {editMembers ? (
                  <td>
                    <Act
                      work={{ setAsideId: message.messageId }}
                      subject={`the set aside ${notice} of ${message.requestId}`}
                      button="Send again"
                      onDone={() => {
                        setDone(`${notice} of ${message.requestId} waits to be sent again.`)
                      }}
                    />
                  </td>
                ) : null}
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
      <QueuePager
        mark={setAsideMark}
        nextAfter={setAsideQueue.data?.nextAfter}
        busy={setAsideQueue.isFetching}
        label="Pages of the set aside top-ups"
      />
    </section>
  )
}
