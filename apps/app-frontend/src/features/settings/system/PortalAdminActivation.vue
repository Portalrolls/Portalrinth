<script setup lang="ts">
import { defineMessages, useVIntl } from '@modrinth/ui'
import { openUrl } from '@tauri-apps/plugin-opener'
import { onUnmounted, ref } from 'vue'

import {
	adminGithubLogin,
	adminSectionsEnabled,
	beginGithubAdminLogin,
	completeGithubAdminLogin,
	logoutGithubAdmin,
	pollGithubAdminLogin,
} from '@/helpers/portal-admin-activation'

const { formatMessage } = useVIntl()
const device = ref<Awaited<ReturnType<typeof beginGithubAdminLogin>> | null>(null)
const busy = ref(false)
const polling = ref(false)
const error = ref('')
const status = ref('')
let cancelled = false

const messages = defineMessages({
	title: { id: 'app.admin-access.title', defaultMessage: 'Portalrinth admin access' },
	description: {
		id: 'app.admin-access.description',
		defaultMessage:
			'Sign in with the GitHub account that owns the Portalrinth repository. Only the repository owner can activate this build.',
	},
	active: {
		id: 'app.admin-access.active',
		defaultMessage: 'Admin access is active for @{login}.',
	},
	signIn: { id: 'app.admin-access.github.sign-in', defaultMessage: 'Continue with GitHub' },
	openGithub: { id: 'app.admin-access.github.open', defaultMessage: 'Open GitHub verification' },
	codeLabel: { id: 'app.admin-access.github.code', defaultMessage: 'Your one-time code' },
	waiting: {
		id: 'app.admin-access.github.waiting',
		defaultMessage: 'Waiting for GitHub authorization…',
	},
	logout: { id: 'app.admin-access.github.logout', defaultMessage: 'Sign out' },
	errorNetwork: {
		id: 'app.admin-access.github.network',
		defaultMessage: 'Could not reach GitHub. Check your connection and try again.',
	},
	errorDenied: {
		id: 'app.admin-access.github.denied',
		defaultMessage: 'GitHub authorization was denied.',
	},
	errorExpired: {
		id: 'app.admin-access.github.expired',
		defaultMessage: 'The one-time code expired. Start again to get a new code.',
	},
	errorNotAllowed: {
		id: 'app.admin-access.github.not-allowed',
		defaultMessage: 'This GitHub account is not the owner of the Portalrinth repository.',
	},
	errorGeneric: {
		id: 'app.admin-access.github.generic',
		defaultMessage: 'GitHub sign-in failed. Please try again.',
	},
})

function wait(ms: number): Promise<void> {
	return new Promise((resolve) => setTimeout(resolve, ms))
}

async function openVerification(): Promise<void> {
	if (!device.value) return
	try {
		await openUrl(device.value.verificationUri)
	} catch {
		error.value = 'network'
	}
}

async function activate(): Promise<void> {
	if (busy.value || polling.value) return
	cancelled = false
	busy.value = true
	error.value = ''
	status.value = ''
	device.value = null

	try {
		const authorization = await beginGithubAdminLogin()
		device.value = authorization
		void openVerification()

		polling.value = true
		const deadline = Date.now() + authorization.expiresIn * 1000
		let interval = Math.max(authorization.interval, 5) * 1000

		while (!cancelled && Date.now() < deadline) {
			await wait(interval)
			if (cancelled) return

			const result = await pollGithubAdminLogin(authorization.deviceCode)
			switch (result.status) {
				case 'pending':
					status.value = 'waiting'
					break
				case 'slow_down':
					interval += result.interval * 1000
					status.value = 'waiting'
					break
				case 'authorized':
					completeGithubAdminLogin(result.login)
					device.value = null
					status.value = ''
					return
				case 'not_allowed':
					error.value = 'not-allowed'
					device.value = null
					return
				case 'denied':
					error.value = 'denied'
					device.value = null
					return
				case 'expired':
					error.value = 'expired'
					device.value = null
					return
			}
		}

		if (!cancelled && device.value) {
			error.value = 'expired'
			device.value = null
		}
	} catch (cause) {
		error.value = cause instanceof TypeError ? 'network' : 'generic'
	} finally {
		busy.value = false
		polling.value = false
	}
}

function errorMessage() {
	switch (error.value) {
		case 'network':
			return messages.errorNetwork
		case 'denied':
			return messages.errorDenied
		case 'expired':
			return messages.errorExpired
		case 'not-allowed':
			return messages.errorNotAllowed
		case 'generic':
			return messages.errorGeneric
		default:
			return null
	}
}

function logout(): void {
	cancelled = true
	device.value = null
	status.value = ''
	error.value = ''
	logoutGithubAdmin()
}

onUnmounted(() => {
	cancelled = true
})
</script>

<template>
	<section class="flex flex-col gap-3">
		<div>
			<h2 class="m-0 text-lg font-semibold text-contrast">{{ formatMessage(messages.title) }}</h2>
			<p class="mt-1 text-sm text-secondary">{{ formatMessage(messages.description) }}</p>
		</div>

		<template v-if="adminSectionsEnabled">
			<p class="text-sm text-brand">
				{{ formatMessage(messages.active, { login: adminGithubLogin ?? 'GitHub' }) }}
			</p>
			<button
				type="button"
				class="w-fit rounded-lg border border-button-border px-4 py-2 font-semibold text-contrast"
				@click="logout"
			>
				{{ formatMessage(messages.logout) }}
			</button>
		</template>

		<template v-else>
			<button
				type="button"
				:disabled="busy || polling"
				class="w-fit rounded-lg bg-brand px-4 py-2 font-semibold text-white disabled:opacity-50"
				@click="activate"
			>
				{{ formatMessage(messages.signIn) }}
			</button>

			<div v-if="device" class="flex flex-col gap-2 rounded-lg border border-button-border p-3">
				<p class="m-0 text-sm text-secondary">{{ formatMessage(messages.codeLabel) }}</p>
				<code class="text-xl font-bold tracking-widest text-contrast">{{ device.userCode }}</code>
				<button
					type="button"
					class="w-fit rounded-lg border border-button-border px-4 py-2 font-semibold text-contrast"
					@click="openVerification"
				>
					{{ formatMessage(messages.openGithub) }}
				</button>
				<p v-if="polling" class="m-0 text-sm text-secondary">
					{{ formatMessage(messages.waiting) }}
				</p>
			</div>

			<p v-if="errorMessage()" class="text-sm text-red">{{ formatMessage(errorMessage()!) }}</p>
		</template>
	</section>
</template>
