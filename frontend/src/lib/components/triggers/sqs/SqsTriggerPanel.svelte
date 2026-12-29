<script lang="ts">
	import SqsTriggerEditorInner from './SqsTriggerEditorInner.svelte'
	import { isCloudHosted } from '$lib/cloud'
	import { Alert } from '$lib/components/common'
	import Description from '$lib/components/Description.svelte'
	import { onMount } from 'svelte'
	import { enterpriseLicense } from '$lib/stores'

	let {
		selectedTrigger,
		isFlow,
		path,
		isDeployed = false,
		defaultValues = undefined,
		newDraft = false,
		customLabel = undefined,
		...props
	} = $props()
	let sqsTriggerEditor: SqsTriggerEditorInner | undefined = $state(undefined)

	async function openSqsTriggerEditor(isFlow: boolean, isDraft: boolean) {
		if (isDraft) {
			sqsTriggerEditor?.openNew(isFlow, path, defaultValues)
		} else {
			sqsTriggerEditor?.openEdit(selectedTrigger.path, isFlow, selectedTrigger.draftConfig)
		}
	}

	onMount(() => {
		sqsTriggerEditor && openSqsTriggerEditor(isFlow, selectedTrigger.isDraft ?? false)
	})

	const cloudDisabled = $derived(isCloudHosted())
</script>

{#if !$enterpriseLicense}
	<Alert title="EE Only" type="warning" size="xs">
		SQS triggers are an enterprise only feature.
	</Alert>
{/if}
