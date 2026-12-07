import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { useMutation } from '@tanstack/react-query'
import { exportCsv, exportRowLimit } from './api/export'

function save(fileName: string, blob: Blob) {
  const url = URL.createObjectURL(blob)
  const link = document.createElement('a')
  link.href = url
  link.download = fileName
  document.body.append(link)
  link.click()
  link.remove()
  URL.revokeObjectURL(url)
}

export function ExportMenu({ what, path }: { what: string; path: string }) {
  const exported = useMutation({
    mutationFn: async () => {
      const { fileName, blob } = await exportCsv(path)
      const name = fileName ?? 'export.csv'
      save(name, blob)
      return name
    },
  })
  return (
    <details className="export-menu">
      <summary>Export {what}</summary>
      <div className="stack">
        <p className="summary">
          The file holds every row the filter selects, not only the rows shown, with the columns and the member ids your
          role reads here and the last four digits of an account number. A download holds up to{' '}
          {exportRowLimit.toLocaleString('en-US')} rows, and a larger one is refused with its count. Every export is
          recorded with your name, the filter and the number of rows.
        </p>
        <div className="toolbar">
          <button
            type="button"
            aria-label={`Download ${what} as CSV`}
            disabled={exported.isPending}
            onClick={() => {
              exported.mutate()
            }}
          >
            Download CSV
          </button>
          <button
            type="button"
            aria-label={`Email me the file of ${what}`}
            disabled
            title="Not built yet. It will send an export above the limit of a download."
          >
            Email me the file
          </button>
        </div>
        {exported.data ? (
          <p className="notice notice-success" role="status">
            Downloaded {exported.data}.
          </p>
        ) : null}
        <ErrorNotice error={exported.error} />
      </div>
    </details>
  )
}
