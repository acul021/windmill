<script lang="ts">
	import { Button } from '$lib/components/common'
	import Modal from '$lib/components/common/modal/Modal.svelte'
	import DateInput from '$lib/components/DateInput.svelte'
	import Toggle from '$lib/components/Toggle.svelte'
	import { Loader2 } from 'lucide-svelte'
	import { resource } from 'runed'
	import { AssetService } from '$lib/gen'
	import { enterpriseLicense } from '$lib/stores'
	import type { BackfillSliceState } from './backfillRun'

	// Range backfill of a partitioned ducklake asset (enterprise). The dialog
	// previews the expected partitions in [from, to] against what
	// `materialized_partition` records (the missing/failed set is the
	// worklist), then hands the worklist to the parent, which runs the
	// producer once per slice (see `backfillRun.ts`). Progress state lives in
	// the parent so a run survives closing the dialog.
	interface Props {
		// Controlled by the parent. `$bindable()` without a default per the
		// AGENTS.md ban on `$bindable(default)` for optional props.
		open?: boolean
		assetPath: string
		workspace: string
		// Live per-slice states of the in-flight (or last finished) backfill.
		slices?: BackfillSliceState[]
		running?: boolean
		// Cancellation was requested but the in-flight slice hasn't finished yet.
		cancelRequested?: boolean
		onStart: (producerPath: string, partitions: string[]) => void
		onCancel: () => void
		// Clear the finished run so the range picker shows again.
		onReset: () => void
	}

	let {
		open = $bindable(),
		assetPath,
		workspace,
		slices,
		running,
		cancelRequested,
		onStart,
		onCancel,
		onReset
	}: Props = $props()

	let fromDate = $state<string | undefined>(undefined)
	let toDate = $state<string | undefined>(undefined)
	let onlyMissing = $state(true)

	let preview = resource(
		[() => workspace, () => assetPath, () => fromDate, () => toDate, () => open ?? false],
		async ([ws, path, from, to, isOpen]) => {
			if (!isOpen || !ws || !path || !from || !to) return undefined
			return await AssetService.listAssetPartitionsInRange({ workspace: ws, path, from, to })
		}
	)

	let worklist = $derived.by(() => {
		const parts = preview.current?.partitions ?? []
		const picked = onlyMissing
			? parts.filter((p) => p.status === 'missing' || p.status === 'failed')
			: parts
		return picked.map((p) => p.partition)
	})
	let counts = $derived.by(() => {
		const c = { missing: 0, materialized: 0, failed: 0, running: 0 }
		for (const p of preview.current?.partitions ?? []) c[p.status]++
		return c
	})
	let canStart = $derived(
		!!$enterpriseLicense && !running && !preview.loading && worklist.length > 0
	)

	// Backend errors come back as a plain-text body (windmill_common::error).
	function errText(e: unknown): string {
		const err = e as { body?: unknown; message?: string }
		if (typeof err?.body === 'string' && err.body) return err.body
		return err?.message ?? String(e)
	}

	const previewChipClass: Record<string, string> = {
		missing: 'bg-amber-100 text-amber-800 dark:bg-amber-900/40 dark:text-amber-300',
		failed: 'bg-red-100 text-red-800 dark:bg-red-900/40 dark:text-red-300',
		materialized: 'bg-green-100 text-green-800 dark:bg-green-900/40 dark:text-green-300',
		running: 'bg-blue-100 text-blue-800 dark:bg-blue-900/40 dark:text-blue-300'
	}
	const sliceChipClass: Record<BackfillSliceState['status'], string> = {
		pending: 'bg-surface-secondary text-tertiary',
		running: 'bg-blue-100 text-blue-800 dark:bg-blue-900/40 dark:text-blue-300',
		success: 'bg-green-100 text-green-800 dark:bg-green-900/40 dark:text-green-300',
		failure: 'bg-red-100 text-red-800 dark:bg-red-900/40 dark:text-red-300'
	}
</script>

<Modal
	bind:open={() => open ?? false, (v) => (open = v)}
	title={`Backfill ${assetPath}`}
	cancelText="Close"
>
	<div class="flex flex-col gap-4">
		{#if !$enterpriseLicense}
			<p class="text-sm text-secondary">
				Partition backfill is an enterprise feature. Materializing a single partition is available
				in the open-source edition; reprocessing a historical range requires an enterprise license.
			</p>
		{/if}
	</div>

	{#snippet actions()}
		{#if running}
			<Button variant="default" disabled={cancelRequested} onclick={onCancel}>
				{cancelRequested ? 'Cancelling…' : 'Cancel backfill'}
			</Button>
		{:else if slices?.length}
			<!-- The finished run just changed partition statuses — refresh the
			     range preview along with clearing the run. -->
			<Button
				variant="default"
				onclick={() => {
					onReset()
					preview.refetch()
				}}
			>
				New backfill
			</Button>
		{:else}
			<Button
				variant="accent"
				disabled={!canStart}
				onclick={() => {
					const producer = preview.current?.producer_path
					if (producer) onStart(producer, worklist)
				}}
			>
				Backfill {worklist.length} partition{worklist.length === 1 ? '' : 's'}
			</Button>
		{/if}
	{/snippet}
</Modal>
