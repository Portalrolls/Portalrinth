/**
 * Admin-only Portalrinth sections are unlocked by a saved, authenticated
 * Microsoft Java account. The backend checks the actual Minecraft profile
 * returned for that Microsoft credential; frontend state is only a display
 * gate and is never the source of authorization.
 */
import { invoke } from '@tauri-apps/api/core'
import { ref } from 'vue'

export const adminSectionsEnabled = ref(false)

let refreshSequence = 0

export async function refreshPortalrinthAdminAccess(): Promise<boolean> {
	const sequence = ++refreshSequence
	try {
		const allowed = await invoke<boolean>('plugin:auth|is_portalrinth_admin')
		if (sequence === refreshSequence) {
			adminSectionsEnabled.value = allowed === true
		}
	} catch (error) {
		console.warn('Failed to check Portalrinth admin access:', error)
		if (sequence === refreshSequence) adminSectionsEnabled.value = false
	}
	return adminSectionsEnabled.value
}
