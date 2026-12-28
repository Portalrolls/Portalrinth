import { queryOptions } from '@tanstack/vue-query'
import { computed } from 'vue'

import { hosting_get, hosting_list } from '@/helpers/hosting'

export const hostedServersKey = ['server-hosting', 'servers'] as const

const REFETCH_INTERVAL = 2000

export function hostedServersQueryOptions() {
	return queryOptions({
		queryKey: hostedServersKey,
		queryFn: () => hosting_list(),
		refetchInterval: REFETCH_INTERVAL,
		refetchOnWindowFocus: false,
	})
}

export function hostedServerQueryOptions(id: () => string) {
	return queryOptions({
		// Keep the actual server ID in the key. A getter function here is not
		// unwrapped by Vue Query and makes every server share the same cache key.
		queryKey: computed(() => [...hostedServersKey, 'one', id()] as const),
		queryFn: () => hosting_get(id()),
		enabled: computed(() => Boolean(id())),
		refetchInterval: REFETCH_INTERVAL,
		refetchOnWindowFocus: false,
	})
}
