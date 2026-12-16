export const tones = ['ok', 'warn', 'off', 'danger'] as const

export type Tone = (typeof tones)[number]
