<script setup lang="ts">
import type { Labrinth } from '@modrinth/api-client'
import { RightArrowIcon, ServerStackIcon } from '@modrinth/assets'
import {
	Button,
	defineMessages,
	injectModrinthClient,
	ServersManagePageIndex,
	useDebugLogger,
	useVIntl,
} from '@modrinth/ui'
import { useQuery, useQueryClient } from '@tanstack/vue-query'
import { computed, onMounted, ref } from 'vue'
import { useRouter } from 'vue-router'

import { config } from '@/config'
import { createLocalServerShell, listLocalServers } from '@/platform/app-lib/local-server/commands'
import { toArchonServerV0 } from '@/platform/local-hosting/mappers'
import { useRootBreadcrumb } from '@/shared/breadcrumbs'

const messages = defineMessages({
	breadcrumb: { id: 'app.hosting.title', defaultMessage: 'Hosting' },
	localTitle: { id: 'portalrinth.local-server.title', defaultMessage: 'Free server on this PC' },
	localWarning: {
		id: 'portalrinth.local-server.wip',
		defaultMessage: 'This feature is still being improved. Some options are not available yet.',
	},
	localDescription: {
		id: 'portalrinth.local-server.description',
		defaultMessage: 'Run your own Minecraft Java server on this computer — no hosting subscription required.',
	},
	createLocal: {
		id: 'portalrinth.local-server.create',
		defaultMessage: 'Create server',
	},
	freeBadge: { id: 'portalrinth.local-server.free', defaultMessage: 'FREE' },
	wipBadge: { id: 'portalrinth.local-server.wip-badge', defaultMessage: 'WIP' },
})

const { formatMessage } = useVIntl()
const router = useRouter()
const queryClient = useQueryClient()

const stripePublishableKey = (config.stripePublishableKey as string) || ''

const client = injectModrinthClient()
const creatingLocal = ref(false)
const debug = useDebugLogger('Hosting')
debug('Initializing server list')
onMounted(() => debug('Server list mounted'))

useRootBreadcrumb({
	slot: 'root',
	id: 'servers',
	label: () => formatMessage(messages.breadcrumb),
	to: '/hosting/manage/',
	visual: { type: 'icon', component: ServerStackIcon },
})

const { data: localServers, isPending: localPending } = useQuery({
	queryKey: ['servers', 'local'],
	queryFn: listLocalServers,
	networkMode: 'always',
	select: (servers) => servers.map(toArchonServerV0),
	staleTime: 0,
})

const { data: products } = useQuery({
	queryKey: ['billing', 'products'],
	queryFn: () => client.labrinth.billing_internal.getProducts(),
})

const resolvedProducts = computed<Labrinth.Billing.Internal.Product[]>(() => products.value ?? [])

async function createAndOpenLocalServer(close?: () => boolean | undefined) {
	if (creatingLocal.value) return
	creatingLocal.value = true
	try {
		const created = await createLocalServerShell()
		close?.()
		void queryClient.invalidateQueries({ queryKey: ['servers'] })
		await router.push(`/hosting/manage/${encodeURIComponent(created.id)}`)
	} finally {
		creatingLocal.value = false
	}
}
</script>

<template>
	<ServersManagePageIndex
		:stripe-publishable-key="stripePublishableKey"
		:products="resolvedProducts"
		:local-servers="localServers"
		:local-pending="localPending"
		allow-offline-server-list
	>
		<template #local-server="{ close }">
			<div
				class="card-surface relative mt-4 flex flex-wrap items-center justify-between gap-4 overflow-hidden border border-surface-5 bg-surface-2 p-5 shadow-none"
			>
				<div class="absolute inset-y-0 left-0 w-1 bg-gradient-to-b from-brand to-emerald-500" aria-hidden="true" />
				<div class="flex min-w-0 flex-[1_1_20rem] flex-col gap-1">
					<div class="flex flex-wrap items-center gap-2 text-2xl font-semibold text-contrast">
						{{ formatMessage(messages.localTitle) }}
						<span class="rounded-full bg-emerald-500/10 px-2 py-1 text-xs font-bold text-emerald-400" >{{ formatMessage(messages.freeBadge) }}</span>
						<span class="rounded-full bg-surface-4 px-2 py-1 text-xs font-bold text-orange" >{{ formatMessage(messages.wipBadge) }}</span>
					</div>
					<p class="m-0 text-sm text-secondary">{{ formatMessage(messages.localDescription) }}</p>
					<p class="m-0 text-sm text-orange">{{ formatMessage(messages.localWarning) }}</p>
				</div>
				<Button class="shrink-0" :loading="creatingLocal" @click="createAndOpenLocalServer(close)">
					{{ formatMessage(messages.createLocal) }}
					<RightArrowIcon class="size-4" aria-hidden="true" />
				</Button>
			</div>
		</template>
		<template #local-server-unavailable-hosting>
			<Button
				type="outlined"
				class="mt-3"
				:loading="creatingLocal"
				@click="createAndOpenLocalServer()"
			>
				{{ formatMessage(messages.localTitle) }}
				<span class="rounded-full bg-emerald-500/10 px-2 py-1 text-xs font-bold text-emerald-400">FREE</span>
				<span class="rounded-full bg-surface-4 px-2 py-1 text-xs font-bold text-orange">WIP</span>
			</Button>
			<p class="m-0 mt-2 text-sm text-orange">{{ formatMessage(messages.localWarning) }}</p>
		</template>
	</ServersManagePageIndex>
</template>
