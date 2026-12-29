<script lang="ts">
	import { Button } from './common'
	import { ExternalLink, Loader2, Save } from 'lucide-svelte'
	import { SettingService, WorkerService, WorkspaceService } from '$lib/gen'
	import { sendUserToast } from '$lib/toast'
	import { enterpriseLicense, superadmin } from '$lib/stores'
	import {
		DEFAULT_TAGS_PER_WORKSPACE_SETTING,
		DEFAULT_TAGS_WORKSPACES_SETTING,
		FORK_WORKSPACE_TAG_APPEND_FORK_SUFFIX_SETTING,
		PREVIEW_TAGS_OVERRIDE_SETTING,
		DEPENDENCY_JOB_TAG_SETTING
	} from '$lib/consts'
	import TextInput from './text_input/TextInput.svelte'
	import Toggle from './Toggle.svelte'
	import MultiSelect from './select/MultiSelect.svelte'
	import { safeSelectItems } from './select/utils.svelte'
	import Badge from './common/badge/Badge.svelte'
	import Section from './Section.svelte'
	import ToggleButtonGroup from './common/toggleButton-v2/ToggleButtonGroup.svelte'
	import ToggleButton from './common/toggleButton-v2/ToggleButton.svelte'
	import {
		devWorkspaceTagSuffix,
		loadDevWorkspaceTagSuffix,
		withDevSuffix
	} from '$lib/devWorkspaceTags'
	interface Props {
		defaultTagPerWorkspace?: boolean | undefined
		defaultTagWorkspaces?: string[]
	}

	let {
		defaultTagPerWorkspace = $bindable(undefined),
		defaultTagWorkspaces = $bindable([])
	}: Props = $props()

	let defaultTags = $state<string[] | undefined>(undefined)
	let limitToWorkspaces = $state(false)
	let previewTagsOverride = $state(false)
	let forkAppendForkSuffix = $state(false)
	let dependencyJobTag = $state('')

	// Change detection
	let originalDefaultTagPerWorkspace = $state<boolean | undefined>(defaultTagPerWorkspace)
	let originalDefaultTagWorkspaces = $state<string[]>(defaultTagWorkspaces)
	let originalPreviewTagsOverride = $state(false)
	let originalForkAppendForkSuffix = $state(false)
	let originalDependencyJobTag = $state('')

	// Detect changes
	let hasChanges = $derived(
		originalDefaultTagPerWorkspace !== defaultTagPerWorkspace ||
			JSON.stringify($state.snapshot(originalDefaultTagWorkspaces)?.sort() || []) !==
				JSON.stringify($state.snapshot(defaultTagWorkspaces)?.sort() || []) ||
			originalPreviewTagsOverride !== previewTagsOverride ||
			originalForkAppendForkSuffix !== forkAppendForkSuffix ||
			originalDependencyJobTag.trim() !== dependencyJobTag.trim()
	)

	let workspaces: string[] = $state([])
	async function loadWorkspaces() {
		workspaces = (await WorkspaceService.listWorkspacesAsSuperAdmin()).map((m) => m.id)
	}

	async function loadDefaultTags() {
		try {
			defaultTags = (await WorkerService.geDefaultTags()) ?? []
			defaultTagWorkspaces =
				((await SettingService.getGlobal({
					key: DEFAULT_TAGS_WORKSPACES_SETTING
				})) as any) ?? []
			limitToWorkspaces = defaultTagWorkspaces ? defaultTagWorkspaces.length > 0 : false
			previewTagsOverride =
				((await SettingService.getGlobal({
					key: PREVIEW_TAGS_OVERRIDE_SETTING
				})) as any) ?? false
			originalPreviewTagsOverride = previewTagsOverride
			const forkSetting = (await SettingService.getGlobal({
				key: FORK_WORKSPACE_TAG_APPEND_FORK_SUFFIX_SETTING
			})) as any
			forkAppendForkSuffix = forkSetting ?? false
			originalForkAppendForkSuffix = forkAppendForkSuffix
			dependencyJobTag =
				((await SettingService.getGlobal({
					key: DEPENDENCY_JOB_TAG_SETTING
				})) as any) ?? ''
			originalDependencyJobTag = dependencyJobTag
		} catch (err) {
			sendUserToast(`Could not load default tags: ${err}`, true)
		}
	}

	async function handleSave() {
		await SettingService.setGlobal({
			key: DEFAULT_TAGS_PER_WORKSPACE_SETTING,
			requestBody: {
				value: defaultTagPerWorkspace
			}
		})
		await SettingService.setGlobal({
			key: DEFAULT_TAGS_WORKSPACES_SETTING,
			requestBody: {
				value:
					limitToWorkspaces && defaultTagWorkspaces && defaultTagWorkspaces.length > 0
						? defaultTagWorkspaces
						: undefined
			}
		})
		await SettingService.setGlobal({
			key: PREVIEW_TAGS_OVERRIDE_SETTING,
			requestBody: {
				value: previewTagsOverride
			}
		})
		await SettingService.setGlobal({
			key: FORK_WORKSPACE_TAG_APPEND_FORK_SUFFIX_SETTING,
			requestBody: {
				value: forkAppendForkSuffix
			}
		})

		await SettingService.setGlobal({
			key: DEPENDENCY_JOB_TAG_SETTING,
			requestBody: {
				value: dependencyJobTag.trim() || undefined
			}
		})

		// Update original state after save
		originalDefaultTagPerWorkspace = defaultTagPerWorkspace
		originalDefaultTagWorkspaces = [...(defaultTagWorkspaces || [])]
		originalPreviewTagsOverride = previewTagsOverride
		originalForkAppendForkSuffix = forkAppendForkSuffix
		originalDependencyJobTag = dependencyJobTag

		loadDefaultTags()
		sendUserToast('Saved')
	}

	loadDefaultTags()
	loadWorkspaces()
	loadDevWorkspaceTagSuffix()
</script>

<Section label="Default tags">
	<div class="text-2xs text-secondary mb-2">
		Jobs that have not been specifically assigned custom tags will use a <a
			href="https://www.windmill.dev/docs/core_concepts/worker_groups#default-worker-group"
			target="_blank"
			class="gap-1 items-baseline">default tags <ExternalLink size={12} class="inline-block" /></a
		> based on the language they are in or their kind.
	</div>

	{#snippet action()}
		{#if !$enterpriseLicense}
			<span class="text-secondary text-xs">Read only</span>
		{/if}
	{/snippet}

	{#if defaultTagPerWorkspace == undefined || defaultTags == undefined}
		<Loader2 class="animate-spin" />
	{:else if !$enterpriseLicense}
		<!-- Tag List -->
		<div class="flex gap-y-1 gap-x-2 flex-wrap">
			{#each $state.snapshot(defaultTags).sort() as tag (tag)}
				<Badge color="blue">{defaultTagPerWorkspace ? `${tag}-$workspace` : tag}</Badge>
			{/each}
		</div>
	{/if}
</Section>
