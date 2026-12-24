<script lang="ts">
	import { onMount } from 'svelte';
	import LocalSwitch from '#lib/components/LocalSwitch.svelte';
	import {
		clearHistory,
		historyEnabled,
		setHistoryEnabled,
		watchHistory
	} from '#lib/motet/recent-worlds.js';

	let enabled = $state<boolean>();
	let issue = $state('');
	let status = $state('');

	function refresh() {
		status = '';

		try {
			enabled = historyEnabled();
			issue = '';
		} catch {
			issue = 'Could not read history settings in this browser.';
		}
	}

	onMount(() => watchHistory(refresh));

	function change(next: boolean) {
		status = '';

		try {
			setHistoryEnabled(next);
			refresh();
		} catch {
			issue = 'Could not change history settings in this browser.';
		}
	}

	function clear() {
		if (
			!confirm('Clear recent public Worlds for everyone using this browser? This cannot be undone.')
		)
			return;

		try {
			clearHistory();
			status = 'Recent Worlds cleared.';
			issue = '';
		} catch {
			issue = 'Could not clear recent Worlds.';
		}
	}
</script>

<div class="privacy">
	<h3>Recent Worlds</h3>
	<p>Anyone using this browser can see recent public Worlds on Home, even after sign-out.</p>
	{#if enabled !== undefined}
		<LocalSwitch
			label="Remember public Worlds"
			help="Turning this off hides the list and stops adding visits. It doesn’t erase earlier visits."
			checked={enabled}
			{change}
		/>
		<div class="row">
			<span class="m-field__help"
				>Clear the list for everyone in this browser. Saved places and drafts stay intact.</span
			>
			<button
				class="m-button m-button--variant_outline m-button--tone_danger m-button--size_sm"
				type="button"
				onclick={clear}>Clear recent Worlds</button
			>
		</div>
	{/if}
	{#if issue}<p role="alert">{issue}</p>{/if}
	{#if status}<p role="status">{status}</p>{/if}
</div>

<style>
	.privacy {
		max-width: 600px;
	}
	h3 {
		font: var(--text-ui-title);
		margin: 0;
	}
	p {
		margin: 8px 0;
		color: var(--ink-muted);
	}
	.row {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 12px;
		margin-block: 16px;
	}
	.row span {
		flex: 1 1 230px;
	}
</style>
