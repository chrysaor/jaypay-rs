import { QueryClientProvider } from '@tanstack/react-query'
import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import { BrowserRouter } from 'react-router'
import { App } from './App'
import { consoleQueryClient } from './queryClient'
import '@jaypay/ui/theme.css'
import '@jaypay/ui/console.css'
import '@jaypay/ui/publicId.css'
import '@jaypay/ui/timeZone.css'
import './styles.css'

const queryClient = consoleQueryClient()

const root = document.getElementById('root')
if (!root) throw new Error('#root element is missing from index.html')

createRoot(root).render(
  <StrictMode>
    <QueryClientProvider client={queryClient}>
      <BrowserRouter>
        <App />
      </BrowserRouter>
    </QueryClientProvider>
  </StrictMode>,
)
