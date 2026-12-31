import { invoke } from '@tauri-apps/api/core'

/**
 * The Terracotta helper's state machine, as the LAN page sees it.
 *
 * `waiting` — idle, ready to host or join. `host-scanning` — waiting for a
 * world opened to LAN in Minecraft. `host-starting` — the room is coming up.
 * `host-ok` — the room is up and shows an invite code. `guest-connecting` and
 * `guest-starting` — somebody is joining. `guest-ok` — joined, and the world
 * answers on a local address. `exception` — the connection broke, with a
 * short reason code.
 */
export type TerracottaPhase =
	| 'waiting'
	| 'host-scanning'
	| 'host-starting'
	| 'host-ok'
	| 'guest-connecting'
	| 'guest-starting'
	| 'guest-ok'
	| 'exception'

export interface TerracottaProfile {
	machine_id: string
	name: string
	vendor: string
	/** `HOST`, `LOCAL` or `GUEST`. */
	kind: string
}

export interface TerracottaState {
	state: TerracottaPhase
	/** Monotonic counter; responses whose index has not grown are stale. */
	index: number
	/** Room invite code, once a room exists. */
	room?: string
	/** The address a guest can connect to, once joined. */
	url?: string
	/** NAT difficulty estimate, while joining. */
	difficulty?: string
	/** Exception reason code, only in the `exception` state. */
	type?: number
	/** Room members and whatever else the helper adds. */
	profiles?: TerracottaProfile[]
	profile_index?: number
	[key: string]: unknown
}

/** What the helper is, before it is asked to do anything. */
export interface TerracottaStatus {
	installed: boolean
	running: boolean
	port: number | null
	version: string | null
	downloading: boolean
}

export async function terracottaStatus(): Promise<TerracottaStatus> {
	return await invoke('plugin:terracotta|terracotta_status')
}

/** Starts the helper if needed (downloading it first when missing). */
export async function terracottaEnsure(): Promise<number> {
	return await invoke('plugin:terracotta|terracotta_ensure')
}

/** Downloads the pinned Terracotta release, returns where the binary landed. */
export async function terracottaDownload(): Promise<string> {
	return await invoke('plugin:terracotta|terracotta_download')
}

export async function terracottaState(): Promise<TerracottaState> {
	return await invoke('plugin:terracotta|terracotta_state')
}

/** Hosts a room: the helper scans for an open LAN world, then opens one. */
export async function terracottaHost(player?: string): Promise<void> {
	await invoke('plugin:terracotta|terracotta_host', { player: player ?? null })
}

/** Joins a room by its invite code. */
export async function terracottaJoin(room: string, player?: string): Promise<void> {
	await invoke('plugin:terracotta|terracotta_join', { room, player: player ?? null })
}

/** Back to idle — "close the room" and "back". */
export async function terracottaReset(): Promise<void> {
	await invoke('plugin:terracotta|terracotta_reset')
}

/** Asks the helper to exit gracefully. */
export async function terracottaQuit(): Promise<void> {
	await invoke('plugin:terracotta|terracotta_quit')
}

/** Stops a helper this launcher started, if one is ours to stop. */
export async function terracottaStop(): Promise<void> {
	await invoke('plugin:terracotta|terracotta_stop')
}

/** Where the helper binary is expected on this machine. */
export async function terracottaBinaryLocation(): Promise<string> {
	return await invoke('plugin:terracotta|terracotta_binary_location')
}

/** Why the helper says it is in the `exception` state. */
export type TerracottaException =
	| 'cannot-reach-host'
	| 'host-connection-lost'
	| 'guest-crashed'
	| 'host-crashed'
	| 'host-world-gone'
	| 'protocol-error'

export function terracottaExceptionOf(type: number | undefined): TerracottaException | null {
	switch (type) {
		case 0:
			return 'cannot-reach-host'
		case 1:
			return 'host-connection-lost'
		case 2:
			return 'guest-crashed'
		case 3:
			return 'host-crashed'
		case 4:
			return 'host-world-gone'
		case 5:
			return 'protocol-error'
		default:
			return null
	}
}
