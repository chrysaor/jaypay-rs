import { OutcomeUnknown } from '@jaypay/api/client'
import { MutationCache, QueryClient } from '@tanstack/react-query'

export function readServerAgain(queryClient: QueryClient) {
  return queryClient.invalidateQueries({ predicate: (query) => query.meta?.local !== true })
}

export function consoleQueryClient() {
  const queryClient: QueryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
    mutationCache: new MutationCache({
      onError: (error) => {
        if (error instanceof OutcomeUnknown) void readServerAgain(queryClient)
      },
    }),
  })
  return queryClient
}
