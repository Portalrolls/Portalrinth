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

/** The 34-character alphabet Terracotta's room codes are built from. */
const CODE_ALPHABET = '0123456789ABCDEFGHJKLMNPQRSTUVWXYZ'

/** The number a code body encodes, or `null` when a char is foreign. */
function codeValue(body: string): bigint | null {
	let value = 0n
	for (const char of body) {
		const index = CODE_ALPHABET.indexOf(char === 'I' ? '1' : char === 'O' ? '0' : char)
		if (index < 0) return null
		value = value * 34n + BigInt(index)
	}
	return value
}

/**
 * Brings a room code to the one shape Terracotta's parser accepts,
 * `U/XXXX-XXXX-XXXX-XXXX`, and verifies its checksum, so a typo is caught
 * before the helper is even asked. A code standing inside copied text is
 * picked out the way Terracotta picks it out; a code with lost or misplaced
 * dashes is repaired, since that is what a hand-typed code usually suffers.
 * A single wrong character still breaks the checksum — the caller shows the
 * "check the code" message then, instead of a bare HTTP 400 from the helper.
 * Returns the normalised code, or `null` when the code cannot be correct.
 */
export function normalizeRoomCode(raw: string): string | null {
	const cleaned = raw
		.replace(/\s+/g, '')
		.replace(/[\u2010-\u2015\u2212\uFE63\uFF0D]/g, '-')
		.toUpperCase()
	for (let start = cleaned.indexOf('U/'); start !== -1; start = cleaned.indexOf('U/', start + 1)) {
		const body = cleaned.slice(start + 2, start + 21)
		if (/^[0-9A-Z]{4}-[0-9A-Z]{4}-[0-9A-Z]{4}-[0-9A-Z]{4}$/.test(body)) {
			const value = codeValue(body.replace(/-/g, ''))
			if (value !== null && value % 7n === 0n) return `U/${body}`
		}
	}
	const body = (cleaned.startsWith('U/') ? cleaned.slice(2) : cleaned).replace(/-/g, '')
	if (/^[0-9A-Z]{16}$/.test(body)) {
		const value = codeValue(body)
		if (value !== null && value % 7n === 0n) {
			return `U/${body.slice(0, 4)}-${body.slice(4, 8)}-${body.slice(8, 12)}-${body.slice(12)}`
		}
	}
	return null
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
