import { ModrinthApiError } from '@modrinth/api-client'
import { nextTick, type Ref, ref } from 'vue'

import type UnknownFileWarningModal from '#ui/components/modal/UnknownFileWarningModal.vue'
import { useUploadSessionUpload } from '#ui/composables/hosting/kyros-session-upload'
import { defineMessages, useVIntl } from '#ui/composables/i18n'
import type { ContentType } from '#ui/layouts/shared/content-tab/types'
import {
	injectModrinthClient,
	injectModrinthServerContext,
	injectNotificationManager,
} from '#ui/providers'

const SKIP_UNKNOWN_FILE_WARNING_KEY = 'hosting-skip-unknown-file-warning'

const UPLOAD_EXTENSIONS: Record<ContentType, string> = {
	mod: '.jar',
	plugin: '.jar',
	datapack: '.zip',
	resourcepack: '.zip',
	shader: '.zip',
}

const messages = defineMessages({
	failedToUpload: {
		id: 'hosting.content.failed-to-upload',
		defaultMessage: 'Failed to upload file',
	},
})

export function useContentUpload(options: { actionDisabled: Readonly<Ref<boolean>> }) {
	const { formatMessage } = useVIntl()
	const client = injectModrinthClient()
	const { addNotification } = injectNotificationManager()
	const { worldId, uploadState, cancelUpload } = injectModrinthServerContext()
	const uploadSession = useUploadSessionUpload({
		client,
		scope: 'content',
		worldId,
		uploadState,
		cancelUpload,
	})

	const unknownFileWarningModal = ref<InstanceType<typeof UnknownFileWarningModal> | null>()
	const unknownFileName = ref('')
	let resolveUnknownFileConfirmation: ((confirmed: boolean) => void) | null = null

	async function isFileOnModrinth(file: File) {
		const digest = await crypto.subtle.digest('SHA-1', await file.arrayBuffer())
		const hash = Array.from(new Uint8Array(digest), (byte) =>
			byte.toString(16).padStart(2, '0'),
		).join('')

		try {
			await client.labrinth.versions_v2.getVersionFromFileHash(hash, 'sha1')
			return true
		} catch (error) {
			return !(error instanceof ModrinthApiError && error.statusCode === 404)
		}
	}

	function confirmUnknownFile(fileName: string) {
		if (localStorage.getItem(SKIP_UNKNOWN_FILE_WARNING_KEY) === 'true') {
			return Promise.resolve(true)
		}

		unknownFileName.value = fileName
		return new Promise<boolean>((resolve) => {
			resolveUnknownFileConfirmation = resolve
			void nextTick(() => unknownFileWarningModal.value?.show())
		})
	}

	function resolveUnknownFileWarning(confirmed: boolean) {
		const resolve = resolveUnknownFileConfirmation
		resolveUnknownFileConfirmation = null
		unknownFileName.value = ''
		resolve?.(confirmed)
	}

	function handleUnknownFileContinue(dontShowAgain: boolean) {
		if (dontShowAgain) localStorage.setItem(SKIP_UNKNOWN_FILE_WARNING_KEY, 'true')
		resolveUnknownFileWarning(true)
	}

	async function uploadFiles(files: File[], type?: ContentType) {
		try {
			const recognized = await Promise.all(files.map(isFileOnModrinth))
			const confirmedFiles: File[] = []
			for (const [index, file] of files.entries()) {
				if (recognized[index] || (await confirmUnknownFile(file.name))) confirmedFiles.push(file)
			}
			if (confirmedFiles.length === 0) return

			// The kind hint lets locally hosted servers place the files into the
			// folder that matches the content type (mods/plugins/datapacks/…).
			await uploadSession.uploadFiles(
				confirmedFiles.map((file) => ({ file, filename: file.name })),
				{ localContentKind: type },
			)
		} catch (err) {
			addNotification({
				type: 'error',
				title: formatMessage(messages.failedToUpload),
				text: err instanceof Error ? err.message : undefined,
			})
		}
	}

	function pickFiles(accept: string, onPicked: (files: File[]) => void) {
		if (options.actionDisabled.value) return
		const input = document.createElement('input')
		input.type = 'file'
		input.multiple = true
		input.accept = accept
		input.onchange = () => {
			if (!input.files || !worldId.value) return
			onPicked(Array.from(input.files))
		}
		input.click()
	}

	function upload(type: ContentType) {
		pickFiles(UPLOAD_EXTENSIONS[type], (files) => void uploadFiles(files, type))
	}

	/** The page-level «Upload files» button: any supported content type. */
	function openUploadPicker() {
		pickFiles(
			[...new Set(Object.values(UPLOAD_EXTENSIONS))].join(','),
			(files) => void uploadFiles(files),
		)
	}

	return {
		upload,
		uploadFiles: openUploadPicker,
		unknownFileWarningModal,
		unknownFileName,
		resolveUnknownFileWarning,
		handleUnknownFileContinue,
	}
}
