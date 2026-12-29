<script lang="ts">
	import DataTable from '$lib/components/table/DataTable.svelte'
	import Head from '$lib/components/table/Head.svelte'
	import Cell from '$lib/components/table/Cell.svelte'
	import SettingsPageHeader from '$lib/components/settings/SettingsPageHeader.svelte'
	import Select from '$lib/components/select/Select.svelte'
	import TextInput from '$lib/components/text_input/TextInput.svelte'
	import ConfirmationModal from '$lib/components/common/confirmationModal/ConfirmationModal.svelte'
	import { Alert, Badge, Button } from '$lib/components/common'
	import { UserService, type TokenForReview, type TokenRisk, type TokenRiskCounts } from '$lib/gen'
	import { displayDate } from '$lib/utils'
	import { sendUserToast } from '$lib/toast'
	import { Trash } from 'lucide-svelte'
	import { Debounced, watch } from 'runed'
	import {
		tokenRiskSummary,
		TOKEN_RISK_INFO,
		TOKEN_RISKS
	} from '$lib/components/settings/tokenRisks'
	import { MCP_SESSION } from '$lib/components/mcp/McpAccessPicker.svelte'
	import { enterpriseLicense } from '$lib/stores'

	const perPage = 100

	let tokens: TokenForReview[] = $state([])
	let counts: TokenRiskCounts | undefined = $state(undefined)
	let hasMore = $state(false)
	let loading = $state(false)
	let loadFailed = $state(false)
	let flagFilter: TokenRisk | 'any' | 'all' = $state('any')
	let search = $state('')
	const debouncedSearch = new Debounced(() => search.trim(), 300)
	let toDelete: TokenForReview | undefined = $state(undefined)
	let deleting = $state(false)
	// Drops a response that a newer filter or search has overtaken.
	let requestId = 0
	// The last row the server returned, which the shown list may have dropped as a repeat: a
	// cursor taken from the shown list would stall on a page of repeats.
	let cursor: TokenForReview | undefined = undefined

	async function loadCounts() {
		try {
			counts = await UserService.getTokenRiskCountsAsSuperAdmin()
			loadFailed = false
		} catch (e) {
			loadFailed = true
			sendUserToast(`Failed to count tokens: ${e}`, true)
		}
	}
	loadCounts()

	async function load(more: boolean) {
		const id = ++requestId
		const last = more ? cursor : undefined
		loading = true
		try {
			const page = await UserService.listTokensAsSuperAdmin({
				flag: flagFilter === 'any' ? undefined : flagFilter,
				search: debouncedSearch.current || undefined,
				perPage,
				afterLastUsedAt: last?.last_used_at,
				afterTokenPrefix: last?.token_prefix
			})
			if (id !== requestId) return
			if (more) {
				// A token used since the previous page moved behind the cursor and comes back.
				const seen = new Set(tokens.map((t) => `${t.email}:${t.token_prefix}`))
				tokens = [...tokens, ...page.filter((t) => !seen.has(`${t.email}:${t.token_prefix}`))]
			} else {
				tokens = page
			}
			if (page.length > 0) cursor = page[page.length - 1]
			hasMore = page.length === perPage
		} catch (e) {
			if (id !== requestId) return
			sendUserToast(`Failed to load tokens: ${e}`, true)
		} finally {
			if (id === requestId) loading = false
		}
	}

	watch([() => $enterpriseLicense, () => flagFilter, () => debouncedSearch.current], () => {
		{}
	})

	let riskSummary = $derived(tokenRiskSummary(counts))
	let flagItems = $derived([
		{ value: 'any', label: 'Any flag' },
		...TOKEN_RISKS.map((r) => ({
			value: r,
			label: counts ? `${TOKEN_RISK_INFO[r].badge} (${counts[r]})` : TOKEN_RISK_INFO[r].badge
		})),
		{ value: 'all', label: 'All tokens' }
	])

	function shownScopes(scopes: string[] | undefined): string {
		return (scopes ?? []).filter((s) => s !== MCP_SESSION).join(', ')
	}

	async function confirmDelete() {
		const t = toDelete
		if (!t?.email) return
		deleting = true
		try {
			await UserService.deleteTokenAsSuperAdmin({ email: t.email, tokenPrefix: t.token_prefix })
			tokens = tokens.filter((x) => !(x.email === t.email && x.token_prefix === t.token_prefix))
			if (counts) {
				const next = { ...counts }
				for (const r of t.risks) next[r] = Math.max(0, next[r] - 1)
				counts = next
			}
			sendUserToast(`Deleted token ${t.token_prefix}**** of ${t.email}`)
			toDelete = undefined
		} catch (e) {
			sendUserToast(`Failed to delete token: ${e}`, true)
		} finally {
			deleting = false
		}
	}
</script>

<SettingsPageHeader
	title="Token review"
	description="API tokens of every user on the instance, least recently used first. Tokens the server expires or renews on its own (login sessions, job, app, MCP and impersonation tokens) are left out."
/>

{#if riskSummary.length > 0}
	<div class="mb-4">
		<Alert type="warning" size="xs" title="Tokens to review across the instance">
			<ul class="list-disc pl-4">
				{#each riskSummary as line (line)}
					<li>{line}</li>
				{/each}
			</ul>
		</Alert>
	</div>
{:else if counts && !loadFailed}
	<div class="mb-4">
		<Alert type="success" size="xs" title="No token needs a review" />
	</div>
{/if}

{#if !$enterpriseLicense}
	<Alert type="info" size="xs" title="The token list requires Enterprise Edition">
		With an Enterprise license, this page lists every user's tokens, filters them by flag, owner
		or label, and deletes any of them.
	</Alert>
{/if}

<ConfirmationModal
	open={toDelete !== undefined}
	title="Delete token"
	confirmationText="Delete"
	loading={deleting}
	onConfirmed={confirmDelete}
	onCanceled={() => (toDelete = undefined)}
>
	The token {toDelete?.token_prefix}**** {toDelete?.label ? `(${toDelete.label}) ` : ''}of
	{toDelete?.email} stops working immediately. Anything authenticating with it will fail.
</ConfirmationModal>
