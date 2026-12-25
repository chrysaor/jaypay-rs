import { chooseTimeZone, timeZones, useTimeZone } from './timeZone'

export function TimeZoneSetting() {
  const zone = useTimeZone()
  const names = timeZones()
  return (
    <label className="time-zone">
      Times in
      <select value={zone} onChange={(event) => { chooseTimeZone(event.target.value); }}>
        {(names.includes(zone) ? names : [zone, ...names]).map((name) => (
          <option key={name} value={name}>
            {name}
          </option>
        ))}
      </select>
    </label>
  )
}
