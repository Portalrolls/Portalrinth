import { useStorage } from '@vueuse/core'
import { computed } from 'vue'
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

const activated = useStorage<boolean>('portalrinth-github-admin-authorized', false)
const githubLogin = useStorage<string | null>('portalrinth-github-admin-login', null)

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
	return invoke('plugin:github-admin|poll_login', { deviceCode })
}

export function completeGithubAdminLogin(login: string): void {
	githubLogin.value = login
	activated.value = true
}

export function logoutGithubAdmin(): void {
	activated.value = false
	githubLogin.value = null
}
