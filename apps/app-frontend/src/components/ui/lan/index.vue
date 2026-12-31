<script setup lang="ts">
import {
	DownloadIcon,
	GlobeIcon,
	LogInIcon,
	MonitorSmartphoneIcon,
	RadioTowerIcon,
	XCircleIcon,
} from '@modrinth/assets'
import {
	Button,
	commonMessages,
	defineMessages,
	EmptyState,
	injectNotificationManager,
	ReadyTransition,
	useVIntl,
} from '@modrinth/ui'
import { useQuery } from '@tanstack/vue-query'
import { computed, ref, useTemplateRef } from 'vue'

import { getInstanceIconUrl } from '@/helpers/instance'
import type { LanRelayInfo } from '@/helpers/lan'
import {
	terracottaDownload,
	terracottaExceptionOf,
	terracottaHost,
	terracottaJoin,
} from '@/helpers/terracotta'
import { instanceListQueryOptions } from '@/pages/instance/query-options'

import LanJoinFlow from './join-flow.vue'
import LanPublishFlow from './publish-flow.vue'
import LanRelayRow from './row.vue'
import { useTerracottaRoom } from './use-terracotta'

const { formatMessage } = useVIntl()
const messages = defineMessages({
	heading: { id: 'app.lan.heading', defaultMessage: 'LAN' },
	description: {
		id: 'app.lan.description',
		defaultMessage:
			'Play together over the internet: open the world to LAN in Minecraft, and share it with friends from here.',
	},
	emptyHeading: { id: 'app.lan.empty-heading', defaultMessage: 'Nothing is running' },
	emptyDescription: {
		id: 'app.lan.empty-description',
		defaultMessage: 'Start an instance and it will show up here.',
	},
	errorHeading: { id: 'app.lan.error-heading', defaultMessage: 'Failed to read running instances' },
	joinButton: { id: 'app.lan.join-button', defaultMessage: 'Join by code' },
	joinDescription: {
		id: 'app.lan.join.description',
		defaultMessage:
			'Got a code from a friend? Enter it and the world appears in your multiplayer list.',
	},
	roomTitle: { id: 'app.lan.room.title', defaultMessage: 'The room is open' },
	roomHostHint: {
		id: 'app.lan.room.host-hint',
		defaultMessage:
			'Friends join with the code above, or by double-clicking "Terracotta Lobby" in Minecraft.',
	},
	roomGuestHint: {
		id: 'app.lan.room.guest-hint',
		defaultMessage: 'Connected. The world also shows up in your multiplayer list.',
	},
	roomWaitingScan: {
		id: 'app.lan.room.waiting-scan',
		defaultMessage: 'Waiting for a world opened to LAN in Minecraft…',
	},
	roomStarting: { id: 'app.lan.room.starting', defaultMessage: 'The room is coming up…' },
	roomConnecting: { id: 'app.lan.room.connecting', defaultMessage: 'Connecting to the room…' },
	roomReaching: { id: 'app.lan.room.reaching', defaultMessage: 'Reaching the host\u2019s world…' },
	roomClose: { id: 'app.lan.room.close', defaultMessage: 'Close the room' },
	roomLeaving: { id: 'app.lan.room.leaving', defaultMessage: 'Leave the room' },
	roomException: { id: 'app.lan.room.exception', defaultMessage: 'The connection broke' },
	'exception.cannotReachHost': {
		id: 'app.lan.room.exception.cannot-reach-host',
		defaultMessage: 'The host\u2019s room is closed or the network is unstable.',
	},
	'exception.hostConnectionLost': {
		id: 'app.lan.room.exception.host-connection-lost',
		defaultMessage: 'The connection to the host was lost.',
	},
	'exception.guestCrashed': {
		id: 'app.lan.room.exception.guest-crashed',
		defaultMessage: 'Your Terracotta helper crashed.',
	},
	'exception.hostCrashed': {
		id: 'app.lan.room.exception.host-crashed',
		defaultMessage: 'The host\u2019s Terracotta helper crashed.',
	},
	'exception.hostWorldGone': {
		id: 'app.lan.room.exception.host-world-gone',
		defaultMessage: 'The host left the world, so the room closed.',
	},
	'exception.protocolError': {
		id: 'app.lan.room.exception.protocol-error',
		defaultMessage: 'Something went wrong on the way here.',
	},
	statusDownloading: {
		id: 'app.lan.status.downloading',
		defaultMessage: 'Downloading Terracotta…',
	},
	statusNotInstalled: {
		id: 'app.lan.status.not-installed',
		defaultMessage: 'Terracotta, the helper behind LAN play, is not downloaded yet.',
	},
	statusInstall: { id: 'app.lan.status.install', defaultMessage: 'Download Terracotta' },
	players: { id: 'app.lan.room.players', defaultMessage: 'In the room' },
	copyCode: { id: 'app.lan.room.copy-code', defaultMessage: 'Copy the code' },
	hostTag: { id: 'app.lan.room.host-tag', defaultMessage: 'Host' },
	hostAgain: { id: 'app.lan.room.host-again', defaultMessage: 'Open to friends again' },
})

const { relays, relaysQuery, state, status, closing, closeRoom, copyText, refresh } =
	useTerracottaRoom()

const publishFlow = useTemplateRef<InstanceType<typeof LanPublishFlow>>('publishFlow')
const joinFlow = useTemplateRef<InstanceType<typeof LanJoinFlow>>('joinFlow')

/** The helper downloads itself on first use; the banner hands out a retry. */
const { handleError } = injectNotificationManager()
const installing = ref(false)

async function install() {
	installing.value = true
	try {
		await terracottaDownload()
	} catch (error) {
		handleError(error)
	} finally {
		installing.value = false
		await refresh()
	}
}

function publish(relay: LanRelayInfo) {
	publishFlow.value?.open(relay, iconsByInstance.value.get(relay.instance_id) ?? null)
}

function join() {
	joinFlow.value?.open()
}

async function hostAgain() {
	await terracottaHost(undefined)
}

const exceptionMessage = computed(() => {
	const phase = state.value?.state
	if (phase !== 'exception') return ''
	const key = terracottaExceptionOf(state.value?.type)
	return key ? formatMessage(exceptionMessages[key]) : ''
})

const exceptionMessages = {
	'cannot-reach-host': messages['exception.cannotReachHost'],
	'host-connection-lost': messages['exception.hostConnectionLost'],
	'guest-crashed': messages['exception.guestCrashed'],
	'host-crashed': messages['exception.hostCrashed'],
	'host-world-gone': messages['exception.hostWorldGone'],
	'protocol-error': messages['exception.protocolError'],
} as const

const roomActive = computed(() => {
	const phase = state.value?.state
	return phase === 'host-ok' || phase === 'guest-ok'
})

const roomBusy = computed(() => {
	const phase = state.value?.state
	return (
		phase === 'host-scanning' ||
		phase === 'host-starting' ||
		phase === 'guest-connecting' ||
		phase === 'guest-starting'
	)
})

const roomLabel = computed(() => {
	switch (state.value?.state) {
		case 'host-scanning':
			return formatMessage(messages.roomWaitingScan)
		case 'host-starting':
			return formatMessage(messages.roomStarting)
		case 'guest-connecting':
			return formatMessage(messages.roomConnecting)
		case 'guest-starting':
			return formatMessage(messages.roomReaching)
		case 'exception':
			return formatMessage(messages.roomException)
		default:
			return ''
	}
})

const roomPlayers = computed(() => state.value?.profiles ?? [])

const instancesQuery = useQuery(instanceListQueryOptions())
const iconsByInstance = computed(
	() =>
		new Map<string, string | null>(
			(instancesQuery.data.value ?? []).map((instance) => [
				instance.id,
				getInstanceIconUrl(instance.icon_path),
			]),
		),
)
</script>

<template>
	<div class="box-border flex h-full flex-col gap-4 overflow-y-auto p-6">
		<div class="flex flex-col gap-1">
			<h1 class="m-0 text-2xl font-bold text-contrast">
				{{ formatMessage(messages.heading) }}
			</h1>
			<p class="m-0 text-secondary">{{ formatMessage(messages.description) }}</p>
		</div>

		<!-- The helper downloads itself on first use; say so instead of a silent page. -->
		<div
			v-if="status && (!status.installed || status.downloading)"
			class="lan-card"
			data-state="ready"
		>
			<div class="flex items-center gap-3">
				<div class="lan-room-icon">
					<RadioTowerIcon />
				</div>
				<span class="min-w-0 flex-1 text-sm text-secondary">
					{{
						status.downloading
							? formatMessage(messages.statusDownloading)
							: formatMessage(messages.statusNotInstalled)
					}}
				</span>
				<Button
					v-if="!status.installed && !status.downloading"
					type="colored"
					color="brand"
					class="shrink-0"
					:loading="installing"
					@click="install"
				>
					<DownloadIcon />
					{{ formatMessage(messages.statusInstall) }}
				</Button>
			</div>
		</div>

		<!-- The room the helper has open, if any: its code, its people, its exit. -->
		<div
			v-if="state && (roomActive || roomBusy || state.state === 'exception')"
			class="lan-card"
			:data-state="state.state === 'exception' ? 'lost' : 'ready'"
		>
			<div class="flex items-center gap-3">
				<div class="lan-room-icon">
					<RadioTowerIcon />
				</div>
				<div class="flex min-w-0 flex-col gap-1">
					<span class="truncate text-lg font-bold text-contrast">
						{{ roomActive ? formatMessage(messages.roomTitle) : roomLabel }}
					</span>
					<span v-if="state.state === 'exception'" class="text-sm text-secondary">
						{{ exceptionMessage }}
					</span>
				</div>
				<div class="ml-auto flex shrink-0 items-center gap-2">
					<Button
						v-if="roomActive && state.room"
						size="sm"
						type="quiet"
						:aria-label="formatMessage(messages.copyCode)"
						@click="copyText(state.room)"
					>
						{{ state.room }}
					</Button>
					<Button size="sm" type="outlined" class="shrink-0" :loading="closing" @click="closeRoom">
						<XCircleIcon />
						{{
							formatMessage(
								state.state.startsWith('host') ? messages.roomClose : messages.roomLeaving,
							)
						}}
					</Button>
				</div>
			</div>

			<div v-if="roomActive" class="lan-card-hint lan-card-hint--ready">
				<RadioTowerIcon class="lan-card-hint-icon" />
				<span class="flex-1">
					{{
						formatMessage(
							state.state === 'host-ok' ? messages.roomHostHint : messages.roomGuestHint,
						)
					}}
				</span>
				<Button
					v-if="state.state === 'host-ok'"
					size="sm"
					type="outlined"
					class="shrink-0"
					@click="hostAgain"
				>
					<RadioTowerIcon />
					{{ formatMessage(messages.hostAgain) }}
				</Button>
			</div>

			<div v-if="state.profiles && state.profiles.length > 0" class="flex flex-col gap-1.5">
				<span class="flex items-center gap-1.5 text-sm font-medium text-secondary">
					<GlobeIcon class="shrink-0" />
					{{ formatMessage(messages.players) }}
					<span class="text-contrast">{{ state.profiles.length }}</span>
				</span>
				<div class="flex flex-wrap gap-2">
					<span
						v-for="profile in roomPlayers"
						:key="profile.machine_id"
						class="rounded-full border border-solid border-surface-5 bg-surface-2 px-2.5 py-0.5 text-sm text-contrast"
					>
						{{ profile.name }}
						<span v-if="profile.kind === 'HOST'" class="text-xs text-secondary">
							· {{ formatMessage(messages.hostTag) }}
						</span>
					</span>
				</div>
			</div>
		</div>

		<!-- Joining somebody else's world by the code they sent over. -->
		<div class="lan-card" data-state="ready">
			<div class="flex items-center gap-3">
				<div class="lan-room-icon">
					<LogInIcon />
				</div>
				<div class="flex min-w-0 flex-1 flex-col gap-1">
					<span class="truncate text-lg font-bold text-contrast">
						{{ formatMessage(messages.joinButton) }}
					</span>
					<span class="text-sm text-secondary">
						{{ formatMessage(messages.joinDescription) }}
					</span>
				</div>
				<Button type="colored" color="brand" class="shrink-0" @click="join">
					<LogInIcon />
					{{ formatMessage(messages.joinButton) }}
				</Button>
			</div>
		</div>

		<ReadyTransition :pending="relaysQuery.isPending.value">
			<EmptyState
				v-if="relaysQuery.isError.value"
				type="error"
				:heading="formatMessage(messages.errorHeading)"
				:description="relaysQuery.error.value?.message"
			>
				<template #actions>
					<Button type="outlined" @click="relaysQuery.refetch()">
						{{ formatMessage(commonMessages.retryButton) }}
					</Button>
				</template>
			</EmptyState>

			<EmptyState
				v-else-if="relays.length === 0"
				type="empty"
				:icon="MonitorSmartphoneIcon"
				:heading="formatMessage(messages.emptyHeading)"
				:description="formatMessage(messages.emptyDescription)"
			/>

			<div v-else class="flex flex-col gap-2">
				<LanRelayRow
					v-for="relay in relays"
					:key="relay.process_uuid"
					:relay="relay"
					:icon-url="iconsByInstance.get(relay.instance_id) ?? null"
					:publishing="false"
					:stopping="false"
					@publish="publish"
				/>
			</div>
		</ReadyTransition>

		<LanPublishFlow ref="publishFlow" :host="terracottaHost" @copy="copyText" />
		<LanJoinFlow ref="joinFlow" :join="terracottaJoin" />
	</div>
</template>

<style scoped lang="scss">
.lan-card {
	display: flex;
	flex-direction: column;
	gap: 0.875rem;
	padding: 1rem;
	border-radius: var(--radius-lg, 0.75rem);
	border: 1px solid var(--surface-5);
	background: var(--surface-2);
}

.lan-room-icon {
	display: grid;
	place-items: center;
	flex-shrink: 0;
	width: 3rem;
	height: 3rem;
	border-radius: 1rem;
	background: var(--surface-4);
	color: var(--color-secondary);

	svg {
		width: 1.5rem;
		height: 1.5rem;
	}
}

.lan-card-hint {
	display: flex;
	align-items: center;
	gap: 0.75rem;
	padding: 0.75rem 1rem;
	border-radius: var(--radius-md, 0.5rem);
	background: var(--surface-3);
	font-size: 0.875rem;
	color: var(--color-primary);

	&--ready {
		color: var(--color-contrast);
	}
}

.lan-card-hint-icon {
	flex-shrink: 0;
	width: 1.25rem;
	height: 1.25rem;
	color: var(--color-secondary);
}
</style>
