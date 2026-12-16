import type { ReactNode } from 'react'
import type { Tone } from './tones'


export function StatusBadge({ tone, children }: { tone?: Tone; children: ReactNode }) {
  return <span className={tone ? `badge badge-${tone}` : 'badge'}>{children}</span>
}
