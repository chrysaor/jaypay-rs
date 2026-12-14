export function Sending({ pending }: { pending: boolean }) {
  if (!pending) return null
  return (
    <p className="notice notice-info" role="status">
      Sending… The row waits for the answer.
    </p>
  )
}
