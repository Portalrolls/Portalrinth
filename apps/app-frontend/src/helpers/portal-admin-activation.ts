import { computed, ref } from 'vue'
import { invoke } from '@tauri-apps/api/core'

export type GithubDeviceAuthorization = {
	deviceCode: string
	userCode: string
	verificationUri: string
	expiresIn: number
	interval: number
}

export type GithubLoginPollResult =
	| { status: 'pending' }
	| { status: 'slow_down'; interval: number }
	| { status: 'authorized'; login: string }
	| { status: 'expired' }
	| { status: 'denied' }
	| { status: 'not_allowed' }

// Authorization is deliberately held by the Rust process, never by a
// frontend-editable LocalStorage flag. It is reset when the launcher exits.
const activated = ref(false)
const githubLogin = ref<string | null>(null)

export const adminSectionsEnabled = computed(
	() => __PORTALRINTH_ADMIN_BUILD__ || activated.value,
)
export const adminGithubLogin = computed(() => githubLogin.value)

export async function beginGithubAdminLogin(): Promise<GithubDeviceAuthorization> {
	return invoke('plugin:github-admin|begin_login')
}

export async function pollGithubAdminLogin(
	deviceCode: string,
): Promise<GithubLoginPollResult> {
	const result = await invoke<GithubLoginPollResult>('plugin:github-admin|poll_login', {
		deviceCode,
	})
	if (result.status === 'authorized') {
		activated.value = true
		githubLogin.value = result.login
	}
	return result
}

export function completeGithubAdminLogin(login: string): void {
	// The backend has already verified the numeric GitHub account ID.
	activated.value = true
	githubLogin.value = login
}

export async function logoutGithubAdmin(): Promise<void> {
	await invoke('plugin:github-admin|logout')
	activated.value = false
	githubLogin.value = null
}
