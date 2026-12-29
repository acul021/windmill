<script lang="ts">
	import NatsTriggerEditorInner from './NatsTriggerEditorInner.svelte'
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
		customLabel = undefined,
		...props
	} = $props()
	let natsTriggerEditor: NatsTriggerEditorInner | undefined = $state(undefined)

	async function openNatsTriggerEditor(isFlow: boolean, isDraft: boolean) {
		if (isDraft) {
			natsTriggerEditor?.openNew(isFlow, path, defaultValues)
		} else {
			natsTriggerEditor?.openEdit(selectedTrigger.path, isFlow, selectedTrigger.draftConfig)
		}
	}

	onMount(() => {
		natsTriggerEditor && openNatsTriggerEditor(isFlow, selectedTrigger.isDraft ?? false)
	})

	const cloudDisabled = $derived(isCloudHosted())
</script>

{#if !$enterpriseLicense}
	<Alert title="EE Only" type="warning" size="xs">
		NATS triggers are an enterprise only feature.
	</Alert>
{/if}
