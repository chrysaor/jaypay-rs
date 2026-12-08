export function Code({ label, children }: { label: string; children: string }) {
  return (
    <figure className="code">
      <figcaption>{label}</figcaption>
      <pre tabIndex={0}>
        <code>{children.trimEnd()}</code>
      </pre>
    </figure>
  )
}

export function Fields({ caption, fields }: { caption: string; fields: { name: string; type: string; what: string }[] }) {
  return (
    <table>
      <caption>{caption}</caption>
      <thead>
        <tr>
          <th scope="col">Field</th>
          <th scope="col">Type</th>
          <th scope="col">What it is</th>
        </tr>
      </thead>
      <tbody>
        {fields.map((field) => (
          <tr key={field.name}>
            <td>
              <code>{field.name}</code>
            </td>
            <td>{field.type}</td>
            <td>{field.what}</td>
          </tr>
        ))}
      </tbody>
    </table>
  )
}
