import react from '@vitejs/plugin-react'
import { resolve } from 'node:path'
import { loadEnv } from 'vite'
import { defineConfig } from 'vitest/config'

export default defineConfig(({ mode }) => {
  const env = loadEnv(mode, resolve(import.meta.dirname, '../..'), 'JAYPAY_')
  return {
    plugins: [react()],
    server: {
      port: 5176,
      proxy: {
        '/api': { target: env.JAYPAY_SETTLEMENT_URL ?? 'http://localhost:8097', changeOrigin: true },
      },
    },
    test: {
      environment: 'jsdom',
      setupFiles: ['./src/test/setup.ts'],
      restoreMocks: true,
      unstubGlobals: true,
      reporters: ['default', 'json'],
      outputFile: { json: 'coverage/test-results.json' },
      coverage: {
        enabled: true,
        provider: 'v8',
        include: ['src/**/*.{ts,tsx}'],
        exclude: ['src/test/**'],
        reporter: ['json-summary'],
      },
    },
  }
})
