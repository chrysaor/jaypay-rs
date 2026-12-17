import { act, fireEvent, render, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { pastedId, shortened, useCopyIdShortcut, useRowIdShortcut } from './ids'
import { PublicId } from './PublicId'

const PAYMENT = 'pay_019b2f6c7d8e7a1b9c3d4e5f3f9c2e1b'

function clipboard(write: (text: string) => Promise<void>) {
  const writeText = vi.fn(write)
  Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true })
  return writeText
}

describe('shortened', () => {
  it('keeps the prefix, the first 4 hex digits and the last 8 around one ellipsis', () => {
    expect(shortened(PAYMENT)).toBe('pay_019b…3f9c2e1b')
  })

  it('leaves an id that is already short as it is', () => {
    expect(shortened('po_0123')).toBe('po_0123')
  })
})

describe('pastedId', () => {
  it('trims the spaces around a pasted id', () => {
    expect(pastedId(`  ${PAYMENT}\n`)).toBe(PAYMENT)
  })
})

describe('PublicId', () => {
  afterEach(() => {
    vi.useRealTimers()
  })

  it('shows the shortened id in a button whose name is the full id', () => {
    render(<PublicId id={PAYMENT} />)

    const button = screen.getByRole('button', { name: PAYMENT })

    expect(button).toHaveTextContent('pay_019b…3f9c2e1b')
    expect(button).toHaveAttribute('aria-expanded', 'false')
  })

  it('opens the full id with a Copy button on a click and closes on Esc, a click outside or a second click', async () => {
    const user = userEvent.setup()
    render(
      <div>
        <PublicId id={PAYMENT} />
        <p>outside</p>
      </div>,
    )
    const button = screen.getByRole('button', { name: PAYMENT })

    await user.click(button)
    const shown = screen.getByRole('dialog', { name: 'Public id' })
    expect(shown).toHaveTextContent(PAYMENT)
    expect(button).toHaveAttribute('aria-expanded', 'true')
    await user.keyboard('{Escape}')
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument()

    await user.click(button)
    await user.click(screen.getByText('outside'))
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument()

    await user.click(button)
    await user.click(button)
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument()
  })

  it('copies the full id from the icon next to it and says so once, keeping the label of the button', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true })
    const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime })
    const writeText = clipboard(() => Promise.resolve())
    render(<PublicId id={PAYMENT} />)
    const copy = screen.getByRole('button', { name: 'Copy public id' })

    await user.click(copy)

    expect(writeText).toHaveBeenCalledWith(PAYMENT)
    expect(screen.getByText('Copied pay_019b…3f9c2e1b')).toHaveAttribute('aria-live', 'polite')
    expect(copy).toHaveAttribute('data-copied', 'true')
    expect(copy).toHaveAccessibleName('Copy public id')
    await act(() => vi.advanceTimersByTimeAsync(2000))
    expect(copy).not.toHaveAttribute('data-copied')
  })

  it('copies the full id from the Copy button of the popover', async () => {
    const user = userEvent.setup()
    const writeText = clipboard(() => Promise.resolve())
    render(<PublicId id={PAYMENT} />)

    await user.click(screen.getByRole('button', { name: PAYMENT }))
    await user.click(screen.getByRole('button', { name: 'Copy' }))

    expect(writeText).toHaveBeenCalledWith(PAYMENT)
  })

  it('selects the full id and tells how to copy it where the clipboard is refused', async () => {
    const user = userEvent.setup()
    clipboard(() => Promise.reject(new Error('refused')))
    render(<PublicId id={PAYMENT} />)

    await user.click(screen.getByRole('button', { name: 'Copy public id' }))

    const shown = await screen.findByRole('dialog', { name: 'Public id' })
    expect(shown).toHaveTextContent('The browser refused to copy. Press Ctrl+C or ⌘C to copy the selected id.')
    expect(window.getSelection()?.toString()).toBe(PAYMENT)
  })

  it('selects the internal id where the clipboard refuses to copy it for staff', async () => {
    const user = userEvent.setup()
    clipboard(() => Promise.reject(new Error('refused')))
    render(<PublicId id={PAYMENT} internal={4182} />)

    await user.click(screen.getByRole('button', { name: PAYMENT }))
    await user.click(screen.getByRole('button', { name: 'Copy internal id' }))

    await screen.findByText('The browser refused to copy. Press Ctrl+C or ⌘C to copy the selected id.')
    expect(window.getSelection()?.toString()).toBe('4182')
  })

  it('selects the id again on each Copy the clipboard refuses', async () => {
    const user = userEvent.setup()
    clipboard(() => Promise.reject(new Error('refused')))
    render(<PublicId id={PAYMENT} />)
    await user.click(screen.getByRole('button', { name: 'Copy public id' }))
    await screen.findByRole('dialog', { name: 'Public id' })
    window.getSelection()?.removeAllRanges()

    await user.click(screen.getByRole('button', { name: 'Copy' }))

    await waitFor(() => {
      expect(window.getSelection()?.toString()).toBe(PAYMENT)
    })
  })

  it('gives the focus back to the id when Esc closes the popover from inside it', async () => {
    const user = userEvent.setup()
    render(<PublicId id={PAYMENT} />)
    const button = screen.getByRole('button', { name: PAYMENT })

    await user.click(button)
    screen.getByRole('button', { name: 'Copy' }).focus()
    await user.keyboard('{Escape}')

    expect(screen.queryByRole('dialog')).not.toBeInTheDocument()
    expect(button).toHaveFocus()
  })

  it('shows the internal id with its own Copy for staff', async () => {
    const user = userEvent.setup()
    const writeText = clipboard(() => Promise.resolve())
    render(<PublicId id={PAYMENT} internal={4182} />)

    await user.click(screen.getByRole('button', { name: PAYMENT }))
    await user.click(screen.getByRole('button', { name: 'Copy internal id' }))

    expect(screen.getByRole('dialog')).toHaveTextContent('Internal id 4182')
    expect(writeText).toHaveBeenCalledWith('4182')
  })

  it('shows the whole id on the page of one resource', () => {
    render(<PublicId id={PAYMENT} whole />)

    expect(screen.getByText(PAYMENT)).toHaveClass('public-id-whole')
    expect(screen.queryByRole('button', { name: PAYMENT })).not.toBeInTheDocument()
    expect(screen.getByRole('button', { name: 'Copy public id' })).toHaveAttribute(
      'title',
      expect.stringContaining('I'),
    )
  })

  it('says a row made before public ids has none, and shows the internal id to staff', () => {
    const { rerender } = render(<PublicId id={null} />)
    expect(screen.getByText('—')).toHaveAccessibleName('No public id yet')

    rerender(<PublicId id={null} internal={17} />)
    expect(screen.getByText('#17')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Copy public id' })).not.toBeInTheDocument()
  })

  it('shows staff the internal id next to the public id while the popover is closed', () => {
    render(<PublicId id={PAYMENT} internal={4182} />)

    expect(screen.getByText('#4182')).toBeVisible()
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument()
  })

  it('shows a merchant the internal id of a row made before public ids, and no internal id once it has one', () => {
    const { rerender } = render(<PublicId id={null} fallback={17} />)
    expect(screen.getByText('17')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Copy public id' })).not.toBeInTheDocument()

    rerender(<PublicId id={PAYMENT} fallback={17} />)
    expect(screen.queryByText(/17/)).not.toBeInTheDocument()
    expect(screen.getByRole('button', { name: PAYMENT })).toBeInTheDocument()
  })
})

function Page({ id, internal }: { id: string | null; internal?: number }) {
  const said = useCopyIdShortcut(id, internal)
  return (
    <div>
      <input aria-label="Note" />
      <p>page</p>
      <PublicId id={REFUND} internal={77} />
      <p role="status">{said}</p>
    </div>
  )
}

describe('useCopyIdShortcut', () => {
  let writeText: ReturnType<typeof clipboard>

  beforeEach(() => {
    writeText = clipboard(() => Promise.resolve())
  })

  it('copies the id that has the focus over the id of the page', () => {
    render(<Page id={PAYMENT} internal={4182} />)
    const refund = screen.getByRole('button', { name: REFUND })

    refund.focus()
    fireEvent.keyDown(refund, { key: 'i', ctrlKey: true })
    fireEvent.keyDown(refund, { key: 'I', ctrlKey: true, shiftKey: true })

    expect(writeText).toHaveBeenNthCalledWith(1, REFUND)
    expect(writeText).toHaveBeenNthCalledWith(2, '77')
  })

  it('copies the public id on Ctrl+I or Cmd+I and the internal id with Shift', () => {
    render(<Page id={PAYMENT} internal={4182} />)

    const plain = new KeyboardEvent('keydown', { key: 'i', ctrlKey: true, bubbles: true, cancelable: true })
    document.body.dispatchEvent(plain)
    fireEvent.keyDown(document.body, { key: 'I', metaKey: true, shiftKey: true })

    expect(plain.defaultPrevented).toBe(true)
    expect(writeText).toHaveBeenNthCalledWith(1, PAYMENT)
    expect(writeText).toHaveBeenNthCalledWith(2, '4182')
  })

  it('points to the Copy button where the clipboard refuses the shortcut, since nothing is selected', async () => {
    clipboard(() => Promise.reject(new Error('refused')))
    render(<Page id={PAYMENT} />)

    fireEvent.keyDown(document.body, { key: 'i', ctrlKey: true })

    expect(await screen.findByRole('status')).toHaveTextContent(
      'The browser refused to copy. Use the Copy button next to the id.',
    )
  })

  it('leaves the keys to a field that takes text and to a page without an id', () => {
    const { rerender } = render(<Page id={PAYMENT} />)
    const typed = new KeyboardEvent('keydown', { key: 'i', ctrlKey: true, bubbles: true, cancelable: true })

    screen.getByRole('textbox', { name: 'Note' }).dispatchEvent(typed)
    rerender(<Page id={null} />)
    const empty = new KeyboardEvent('keydown', { key: 'i', ctrlKey: true, bubbles: true, cancelable: true })
    document.body.dispatchEvent(empty)

    expect(typed.defaultPrevented).toBe(false)
    expect(empty.defaultPrevented).toBe(false)
    expect(writeText).not.toHaveBeenCalled()
  })
})

const REFUND = 'rfd_019b2f6c7d8e7a1b9c3d4e5f0a0b0c0d'
const REFUND_OF_PAYMENT = 'rfd_019b2f6c7d8e7a1b9c3d4e5f0a0b0c0e'
const PAID = 'pay_019b2f6c7d8e7a1b9c3d4e5f0a0b0c0f'

function List() {
  const said = useRowIdShortcut()
  return (
    <div>
      <input aria-label="Search" />
      <table>
        <tbody>
          <tr>
            <td>
              <PublicId id={PAYMENT} internal={4182} />
            </td>
          </tr>
          <tr>
            <td>
              <PublicId id={REFUND} internal={77} />
            </td>
          </tr>
          <tr>
            <td>
              <PublicId id={REFUND_OF_PAYMENT} internal={78} />
              <PublicId id={PAID} internal={4183} />
            </td>
          </tr>
          <tr>
            <td>
              <PublicId id={null} fallback={5} />
              <button type="button">Old row</button>
            </td>
          </tr>
        </tbody>
      </table>
      <p role="status">{said}</p>
    </div>
  )
}

describe('useRowIdShortcut', () => {
  let writeText: ReturnType<typeof clipboard>

  beforeEach(() => {
    writeText = clipboard(() => Promise.resolve())
  })

  it('copies the public id of the row that has the focus, and its internal id with Shift', async () => {
    render(<List />)
    const second = screen.getByRole('button', { name: REFUND })

    second.focus()
    const plain = new KeyboardEvent('keydown', { key: 'i', metaKey: true, bubbles: true, cancelable: true })
    second.dispatchEvent(plain)
    fireEvent.keyDown(second, { key: 'I', ctrlKey: true, shiftKey: true })

    expect(plain.defaultPrevented).toBe(true)
    expect(writeText).toHaveBeenNthCalledWith(1, REFUND)
    expect(writeText).toHaveBeenNthCalledWith(2, '77')
    await waitFor(() => {
      expect(screen.getAllByRole('status').at(-1)).toHaveTextContent('Copied 77')
    })
  })

  it('copies the id that has the focus in a row that shows two', () => {
    render(<List />)
    const payment = screen.getByRole('button', { name: PAID })

    payment.focus()
    fireEvent.keyDown(payment, { key: 'i', ctrlKey: true })
    fireEvent.keyDown(payment, { key: 'I', ctrlKey: true, shiftKey: true })

    expect(writeText).toHaveBeenNthCalledWith(1, PAID)
    expect(writeText).toHaveBeenNthCalledWith(2, '4183')
  })

  it('leaves the keys to a field, to the page outside a row and to a row without a public id', () => {
    render(<List />)
    const events = [screen.getByRole('textbox', { name: 'Search' }), document.body, screen.getByRole('button', { name: 'Old row' })].map((target) => {
      const event = new KeyboardEvent('keydown', { key: 'i', ctrlKey: true, bubbles: true, cancelable: true })
      target.dispatchEvent(event)
      return event
    })

    expect(events.map((event) => event.defaultPrevented)).toEqual([false, false, false])
    expect(writeText).not.toHaveBeenCalled()
  })
})
