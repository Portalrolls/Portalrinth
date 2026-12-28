<script setup lang="ts">
import { useQuery } from '@tanstack/vue-query'
import { computed } from 'vue'
import { useRouter } from 'vue-router'

import { get_organization, get_project_v3, get_user } from '@/helpers/cache.js'
import { curseforgeSearch } from '@/helpers/curseforge'

const props = defineProps<{ href: string }>()
const router = useRouter()

const parsed = computed(() => {
	try {
		const url = new URL(props.href)
		const host = url.hostname.toLowerCase().replace(/^www\./, '')
		const parts = url.pathname.split('/').filter(Boolean)
		if (host === 'modrinth.com' || host === 'modrinth.org') {
			const kind = parts[0]
			if (
				['mod', 'plugin', 'datapack', 'resourcepack', 'shader', 'modpack'].includes(kind) &&
				parts[1]
			) {
				return { source: 'modrinth' as const, kind, slug: parts[1], route: '' }
			}
			if (kind === 'project' && parts[1]) return { source: 'modrinth' as const, kind: 'project', slug: parts[1], route: `/project/${encodeURIComponent(parts[1])}` }
			if (kind === 'user' && parts[1]) return { source: 'modrinth' as const, kind: 'user', slug: parts[1], route: `/user/${encodeURIComponent(parts[1])}` }
			if (kind === 'organization' && parts[1]) return { source: 'modrinth' as const, kind: 'organization', slug: parts[1], route: `/organization/${encodeURIComponent(parts[1])}` }
		}
		if (host === 'curseforge.com') {
			if (['members', 'authors'].includes(parts[0]) && parts[1]) {
				return { source: 'curseforge' as const, kind: 'member', slug: parts[1], route: `/curseforge/member/${encodeURIComponent(parts[1])}?name=${encodeURIComponent(parts[1])}` }
			}
			const kindIndex = parts.findIndex((part) =>
				['mc-mods', 'modpacks', 'texture-packs', 'shaders', 'customization'].includes(part),
			)
			if (kindIndex >= 0 && parts[kindIndex + 1]) {
				const kind = parts[kindIndex] === 'modpacks' ? 'modpack' : parts[kindIndex] === 'texture-packs' ? 'resourcepack' : parts[kindIndex] === 'shaders' ? 'shader' : 'mod'
				return { source: 'curseforge' as const, kind, slug: parts[kindIndex + 1], route: '' }
			}
		}
	} catch { /* malformed or unsupported URL */ }
	return null
})

const query = useQuery(computed(() => ({
	queryKey: ['messenger-link-card', parsed.value?.source, parsed.value?.kind, parsed.value?.slug],
	enabled: !!parsed.value,
	staleTime: 5 * 60 * 1000,
	queryFn: async () => {
		const target = parsed.value!
		if (target.source === 'modrinth' && target.kind === 'user') {
			const user = await get_user(target.slug, 'must_revalidate')
			return { title: user.username || target.slug, icon: user.avatar_url || '', route: target.route }
		}
		if (target.source === 'modrinth' && target.kind === 'organization') {
			const organization = await get_organization(target.slug, 'must_revalidate')
			return { title: organization.name || target.slug, icon: organization.icon_url || '', route: target.route }
		}
		if (target.source === 'modrinth') {
			const project = await get_project_v3(target.slug, 'must_revalidate')
			return {
				title: project.title || target.slug,
				icon: project.icon_url || '',
				route: `/project/${encodeURIComponent(project.slug || project.id || target.slug)}`,
			}
		}
		if (target.kind === 'member') return { title: target.slug, icon: '', route: target.route }
		const result = await curseforgeSearch({
			query: target.slug,
			project_type: target.kind,
			game_versions: [],
			loaders: [],
			category_ids: [],
			sort: 'relevance',
			offset: 0,
			limit: 20,
		})
		const hit = result.hits.find(
			(item) => item.slug?.toLowerCase() === target.slug.toLowerCase(),
		)
		if (!hit) throw new Error('CurseForge project not found')
		return { title: hit.name, icon: hit.icon_url || '', route: `/curseforge/${hit.project_id}` }
	},
})))

const title = computed(() => query.data.value?.title ?? parsed.value?.slug?.replace(/[-_]+/g, ' ') ?? props.href)
const icon = computed(() => query.data.value?.icon ?? '')
const destination = computed(() => parsed.value?.route || query.data.value?.route || '')
const sourceLabel = computed(() =>
	parsed.value?.source === 'curseforge' ? 'CurseForge' : 'Modrinth',
)

function open(): void {
	if (destination.value) void router.push(destination.value)
	else if (parsed.value?.source === 'modrinth') void router.push(`/browse/${parsed.value.kind}?query=${encodeURIComponent(parsed.value.slug)}`)
	else if (parsed.value?.source === 'curseforge') void router.push(`/browse/${parsed.value.kind}?query=${encodeURIComponent(parsed.value.slug)}&src=cf`)
}
</script>

<template>
	<button type="button" class="msgr-link-card" :disabled="!parsed" @click.stop="open">
		<img v-if="icon" class="msgr-link-card__icon" :src="icon" alt="" />
		<span v-else class="msgr-link-card__icon msgr-link-card__fallback">{{ parsed?.source === 'curseforge' ? 'CF' : 'MR' }}</span>
		<span class="msgr-link-card__body">
			<strong>{{ title }}</strong>
			<small>{{ sourceLabel }} · {{ parsed?.kind || 'ссылка' }}</small>
		</span>
		<span class="msgr-link-card__arrow">↗</span>
	</button>
</template>

<style scoped>
.msgr-link-card {
	display: inline-flex;
	max-width: min(100%, 28rem);
	align-items: center;
	gap: 0.65rem;
	margin: 0.2rem 0;
	padding: 0.5rem 0.7rem;
	border: 1px solid color-mix(in srgb, var(--color-brand) 42%, transparent);
	border-radius: 0.7rem;
	background: color-mix(in srgb, var(--color-brand) 9%, var(--msgr-panel, transparent));
	color: var(--color-contrast, inherit);
	font: inherit;
	text-align: left;
	cursor: pointer;
	transition: background-color 140ms ease, border-color 140ms ease;
}
.msgr-link-card:hover {
	border-color: var(--color-brand);
	background: color-mix(in srgb, var(--color-brand) 15%, var(--msgr-panel, transparent));
}
.msgr-link-card__icon {
	width: 2rem;
	height: 2rem;
	flex: 0 0 2rem;
	border-radius: 0.45rem;
	object-fit: cover;
}
.msgr-link-card__fallback {
	display: grid;
	place-items: center;
	background: var(--color-brand);
	color: white;
	font-size: 0.65rem;
	font-weight: 800;
}
.msgr-link-card__body {
	display: flex;
	min-width: 0;
	flex-direction: column;
	gap: 0.1rem;
}
.msgr-link-card__body strong {
	overflow: hidden;
	font-size: 0.88rem;
	text-overflow: ellipsis;
	white-space: nowrap;
}
.msgr-link-card__body small {
	color: var(--color-secondary);
	font-size: 0.72rem;
}
.msgr-link-card__arrow {
	margin-left: auto;
	color: var(--color-brand);
}
</style>
