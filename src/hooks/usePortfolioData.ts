import { useQuery } from '@tanstack/react-query'
import type { PortfolioData } from '../types/portfolio'

export const PORTFOLIO_URL = '/api/portfolio'

async function fetchPortfolio(): Promise<PortfolioData> {
  const response = await fetch(PORTFOLIO_URL)
  if (!response.ok) throw new Error(`Portfolio request failed (${response.status})`)
  return response.json() as Promise<PortfolioData>
}

/**
 * Fetched once per visit. Queries do not run while vite-react-ssg prerenders,
 * so no media list is baked into the HTML and the build needs no API.
 */
export function usePortfolioData() {
  return useQuery({
    queryKey: ['portfolio'],
    queryFn: fetchPortfolio,
    staleTime: Number.POSITIVE_INFINITY,
    gcTime: Number.POSITIVE_INFINITY,
    retry: 1,
  })
}
