<script lang="ts">
	import { onMount } from 'svelte'
	import { Button } from '$lib/components/common'
	import Section from '$lib/components/Section.svelte'
	import TextInput from '$lib/components/text_input/TextInput.svelte'
	import { Popover } from '$lib/components/meltComponents'
	import MultiSelect from '$lib/components/select/MultiSelect.svelte'
	import { Plus, Edit3, Save, X, Trash, ExternalLink } from 'lucide-svelte'
	import { sendUserToast } from '$lib/toast'
	import { twMerge } from 'tailwind-merge'
	import { ConfigService, SettingService, type Alert } from '$lib/gen'
	import Tooltip from './Tooltip.svelte'
	import Badge from './common/badge/Badge.svelte'
	import { enterpriseLicense } from '$lib/stores'

	let queueAlertConfig = $state<Alert[]>([])
	let availableTags = $state<string[]>([])
	let editingRowIndex = $state<number>(-1)
	let editForm = $state<{
		tags_to_monitor: string[]
		jobs_num_threshold: string
		alert_cooldown_seconds: string
		alert_time_threshold_seconds: string
	}>({
		tags_to_monitor: [],
		jobs_num_threshold: '',
		alert_cooldown_seconds: '',
		alert_time_threshold_seconds: ''
	})

	let newAlertForm = $state({
		tags_to_monitor: [] as string[],
		jobs_num_threshold: '3',
		alert_cooldown_seconds: '600',
		alert_time_threshold_seconds: '30'
	})

	let addAlertOpen = $state(false)
	let formErrors = $state<Record<string, string>>({})
	let expandedTagRows = $state<number[]>([])

	const MAX_NUMBER_OF_TAGS_DISPLAYED = 10

	onMount(async () => {
		await fetchConfig()
		availableTags = await fetchWorkerTags()
	})

	async function fetchConfig() {
		try {
			const response = await SettingService.getGlobal({ key: 'alert_job_queue_waiting' })
			queueAlertConfig = (response as any)?.alerts || []
			expandedTagRows = []
		} catch (error) {
			console.error('Failed to fetch config:', error)
		}
	}

	async function fetchWorkerTags(): Promise<string[]> {
		try {
			const response = await ConfigService.listWorkerGroups()
			const workerTagsSet = new Set<string>()

			response.forEach((wg) => {
				const config = wg.config as any
				if (Array.isArray(config?.worker_tags)) {
					config.worker_tags.forEach((tag: string) => workerTagsSet.add(tag))
				}
			})

			return Array.from(workerTagsSet)
		} catch (error) {
			console.error('Failed to fetch worker tags:', error)
			return []
		}
	}

	function startEditing(index: number) {
		editingRowIndex = index
		const config = queueAlertConfig[index]
		editForm = {
			tags_to_monitor: [...config.tags_to_monitor],
			jobs_num_threshold: config.jobs_num_threshold.toString(),
			alert_cooldown_seconds: config.alert_cooldown_seconds.toString(),
			alert_time_threshold_seconds: config.alert_time_threshold_seconds.toString()
		}
		// Reset expanded state when entering edit mode
		expandedTagRows = expandedTagRows.filter((i) => i !== index)
	}

	function cancelEdit() {
		editingRowIndex = -1
		formErrors = {}
	}

	async function saveEdit() {
		if (!validateForm(editForm)) return

		try {
			queueAlertConfig[editingRowIndex] = {
				name: 'Job Queue Alert',
				tags_to_monitor: editForm.tags_to_monitor,
				jobs_num_threshold: parseInt(editForm.jobs_num_threshold),
				alert_cooldown_seconds: parseInt(editForm.alert_cooldown_seconds),
				alert_time_threshold_seconds: parseInt(editForm.alert_time_threshold_seconds)
			}

			await saveQueueAlertConfig()
			editingRowIndex = -1
			formErrors = {}
			sendUserToast('Alert configuration updated successfully')
		} catch (error) {
			sendUserToast('Failed to update alert configuration', true)
		}
	}

	async function deleteAlert(index: number) {
		try {
			queueAlertConfig.splice(index, 1)
			await saveQueueAlertConfig()
			// Clean up expanded state for deleted row and shift indices down
			expandedTagRows = expandedTagRows
				.filter((i) => i !== index)
				.map((i) => (i > index ? i - 1 : i))
			sendUserToast('Alert deleted successfully')
		} catch (error) {
			sendUserToast('Failed to delete alert', true)
		}
	}

	function validateForm(form: typeof editForm | typeof newAlertForm): boolean {
		formErrors = {}
		let isValid = true

		if (form.tags_to_monitor.length === 0) {
			formErrors.tags_to_monitor = 'At least one tag is required'
			isValid = false
		}

		const jobsThreshold = parseInt(form.jobs_num_threshold)
		if (isNaN(jobsThreshold) || jobsThreshold < 1) {
			formErrors.jobs_num_threshold = 'Must be a positive number'
			isValid = false
		}

		const cooldown = parseInt(form.alert_cooldown_seconds)
		if (isNaN(cooldown) || cooldown < 1) {
			formErrors.alert_cooldown_seconds = 'Must be a positive number'
			isValid = false
		}

		const timeThreshold = parseInt(form.alert_time_threshold_seconds)
		if (isNaN(timeThreshold) || timeThreshold < 1) {
			formErrors.alert_time_threshold_seconds = 'Must be a positive number'
			isValid = false
		}

		return isValid
	}

	async function addNewAlert() {
		if (!validateForm(newAlertForm)) return

		try {
			queueAlertConfig.push({
				name: 'Job Queue Alert',
				tags_to_monitor: newAlertForm.tags_to_monitor,
				jobs_num_threshold: parseInt(newAlertForm.jobs_num_threshold),
				alert_cooldown_seconds: parseInt(newAlertForm.alert_cooldown_seconds),
				alert_time_threshold_seconds: parseInt(newAlertForm.alert_time_threshold_seconds)
			})

			await saveQueueAlertConfig()

			// Reset form
			newAlertForm = {
				tags_to_monitor: [],
				jobs_num_threshold: '3',
				alert_cooldown_seconds: '600',
				alert_time_threshold_seconds: '30'
			}

			addAlertOpen = false
			formErrors = {}
			sendUserToast('Alert added successfully')
		} catch (error) {
			sendUserToast('Failed to add alert', true)
		}
	}

	async function saveQueueAlertConfig() {
		await SettingService.setGlobal({
			key: 'alert_job_queue_waiting',
			requestBody: { value: { alerts: queueAlertConfig } }
		})
	}

	function safeSelectItems(items: string[]) {
		return items.map((item) => ({ label: item, value: item }))
	}
</script>

<Section
	label="Queue alerts"
	description={('')}
	eeOnly
>
	{#snippet action()}
		
	{/snippet}

	{#if !$enterpriseLicense}
		<div class="text-xs text-primary">
			Queue Metric Alerts is an enterprise feature allowing you to monitor queues for waiting jobs.
			Please upgrade to access this functionality. <a
				href="https://www.windmill.dev/pricing"
				target="_blank"
				>Learn more about our plans <ExternalLink size={12} class="inline-block" /></a
			>
		</div>
	{/if}
</Section>
