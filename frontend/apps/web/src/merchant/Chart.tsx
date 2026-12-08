export type Bar = { label: string; value: number }

const width = 640
const height = 200
const gap = 4

export function BarChart({ title, bars, format }: { title: string; bars: readonly Bar[]; format: (value: number) => string }) {
  const highest = Math.max(1, ...bars.map((bar) => Math.abs(bar.value)))
  const slot = bars.length === 0 ? width : width / bars.length
  return (
    <svg className="chart" viewBox={`0 0 ${String(width)} ${String(height)}`} role="img" aria-label={`${title}, shown as a chart. The table below gives the same numbers.`}>
      {bars.map((bar, index) => {
        const barHeight = (Math.abs(bar.value) / highest) * (height - 10)
        return (
          <rect
            key={bar.label}
            x={index * slot + gap / 2}
            y={height - barHeight}
            width={Math.max(1, slot - gap)}
            height={barHeight}
            className={bar.value < 0 ? 'chart-bar chart-bar-negative' : 'chart-bar'}
          >
            <title>{`${bar.label}: ${format(bar.value)}`}</title>
          </rect>
        )
      })}
    </svg>
  )
}
