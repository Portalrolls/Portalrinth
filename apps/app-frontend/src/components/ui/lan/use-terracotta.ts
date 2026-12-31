import { defineMessages, injectNotificationManager, useVIntl } from '@modrinth/ui'
import { useMutation, useQuery, useQueryClient } from '@tanstack/vue-query'
import { computed } from 'vue'

import { terracottaReset, terracottaState, terracottaStatus } from '@/helpers/terracotta'

import { lanRelayKey, lanRelaysQueryOptions } from './queries'

const messages = defineMessages({
	copied: { id: 'app.lan.copied', defaultMessage: 'Copied' },
	roomClosed: { id: 'app.lan.room-closed', defaultMessage: 'The room is closed' },
})

export const terracottaStateKey = ['lan', 'terracotta-state'] as const

/** How often the helper's state machine is asked what it is doing. */
const STATE_REFETCH_INTERVAL = 1500

export function terracottaStateQueryOptions() {
	return {
		queryKey: terracottaStateKey,
		queryFn: () => terracottaState(),
		refetchInterval: STATE_REFETCH_INTERVAL,
		refetchOnWindowFocus: false,
		retry: false,
	}
}

export const terracottaStatusKey = ['lan', 'terracotta-status'] as const

export function terracottaStatusQueryOptions() {
	return {
		queryKey: terracottaStatusKey,
		queryFn: () => terracottaStatus(),
		refetchInterval: 5000,
		refetchOnWindowFocus: false,
		retry: false,
	}
}

/** The state the room card renders, kept null while the helper is busy starting. */
export function useTerracottaRoom() {
	const { formatMessage } = useVIntl()
	const { addNotification, handleError } = injectNotificationManager()
	const queryClient = useQueryClient()

	const relaysQuery = useQuery(lanRelaysQueryOptions())
	const relays = computed(() => relaysQuery.data.value ?? [])

	const statusQuery = useQuery(terracottaStatusQueryOptions())
	const stateQuery = useQuery(terracottaStateQueryOptions())

	const state = computed(() => stateQuery.data.value ?? null)

	async function refresh() {
		await Promise.all([
			queryClient.invalidateQueries({ queryKey: lanRelayKey }),
			queryClient.invalidateQueries({ queryKey: terracottaStateKey }),
			queryClient.invalidateQueries({ queryKey: terracottaStatusKey }),
		])
	}

	const resetMutation = useMutation({
		mutationFn: () => terracottaReset(),
		onSuccess: async () => {
			addNotification({ type: 'success', title: formatMessage(messages.roomClosed) })
			await refresh()
		},
		onError: handleError,
	})

	async function copyText(text: string) {
		try {
			await navigator.clipboard.writeText(text)
			addNotification({ type: 'success', title: formatMessage(messages.copied) })
		} catch (error) {
			handleError(error)
		}
	}

	return {
		relays,
		relaysQuery,
		status: computed(() => statusQuery.data.value ?? null),
		state,
		closing: resetMutation.isPending,
		closeRoom: () => resetMutation.mutate(),
		refresh,
		copyText,
	}
}
