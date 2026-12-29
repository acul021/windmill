<script lang="ts">
	import { isCloudHosted } from '$lib/cloud'
	import { Alert } from '$lib/components/common'
	import Description from '$lib/components/Description.svelte'
	import { enterpriseLicense } from '$lib/stores'
	import AzureTriggerEditorInner from './AzureTriggerEditorInner.svelte'
	import { onMount } from 'svelte'

	let {
		selectedTrigger,
		isFlow,
		path,
		isDeployed = false,
		defaultValues = undefined,
		customLabel = undefined,
		...restProps
	} = $props()
	let azureTriggerEditor: AzureTriggerEditorInner | undefined = $state(undefined)

	async function openAzureTriggerEditor(isFlow: boolean, isDraft: boolean) {
		if (isDraft) {
			azureTriggerEditor?.openNew(isFlow, path, defaultValues)
		} else {
			azureTriggerEditor?.openEdit(selectedTrigger.path, isFlow, defaultValues)
		}
	}

	onMount(() => {
		azureTriggerEditor && openAzureTriggerEditor(isFlow, selectedTrigger.isDraft ?? false)
	})

	const cloudDisabled = $derived(isCloudHosted())
</script>

{#if !$enterpriseLicense}
	<Alert title="EE Only" type="warning" size="xs">
		Azure Event Grid triggers are an enterprise only feature.
	</Alert>
{/if}
