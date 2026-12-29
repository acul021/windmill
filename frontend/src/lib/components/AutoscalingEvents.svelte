<script lang="ts">
	import { ConfigService, type AutoscalingEvent } from '$lib/gen'
	import { RefreshCw } from 'lucide-svelte'
	import { Button, Skeleton } from './common'
	import { twMerge } from 'tailwind-merge'
	import TimeAgo from './TimeAgo.svelte'
	import { devopsRole, enterpriseLicense, superadmin } from '$lib/stores'
	import { untrack } from 'svelte'
	import DataTable from './table/DataTable.svelte'
	import Head from './table/Head.svelte'
	import Cell from './table/Cell.svelte'
	import AutoscalingDiagnostics from './AutoscalingDiagnostics.svelte'

	interface Props {
		worker_group: string
	}

	let { worker_group }: Props = $props()

	let loading = $state(true)
	let events: AutoscalingEvent[] | undefined = $state(undefined)
	let limit = $state(5)
	let refreshKey = $state(0)

	async function loadEvents() {
		loading = true
		try {
			events = await ConfigService.listAutoscalingEvents({
				workerGroup: worker_group,
				perPage: limit
			})
		} catch (e) {
			events = []
			console.error(e)
		} finally {
			loading = false
		}
	}
	$effect(() => {
		limit
		worker_group && untrack(() => loadEvents())
	})
</script>

<div class="flex flex-col gap-2">
	<div class="flex flex-row items-center justify-between">
		<div class="flex flex-row items-baseline gap-2">
			<h3 class="text-xs font-semibold text-emphasis">Autoscaling events</h3>
			
		</div>
		
	</div>

	{#if !$enterpriseLicense}
		<div class="text-xs font-normal text-secondary">Autoscaling is an EE feature</div>
	{/if}
</div>
