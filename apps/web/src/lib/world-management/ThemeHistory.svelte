<script lang="ts">
	import {
		at_motet_pilot_themehistory as api,
		type at_motet_pilot_worlddefs as defs
	} from '@motet/lexicons';
	import { onMount, type Snippet } from 'svelte';
	import { procedure, XrpcError } from '#lib/api.js';
	import { themeLabel } from '#lib/motet/theme.js';

	let {
		request,
		restore,
		children
	}: {
		request: api.ThemeHistoryInput;
		restore: (theme: defs.Theme) => void;
		children: Snippet<[defs.Theme]>;
	} = $props();

	const controller = new AbortController();
	let entries = $state.raw<api.Entry[]>();
	let issue = $state('');
	let revision = $state('');
	const selected = $derived(entries?.find((item) => item.rev === revision) ?? entries?.[0]);

	// The last two base32 digits of a repository TID are the clock ID, not time.
	function date(rev: string) {
		const digits = '234567abcdefghijklmnopqrstuvwxyz';
		let micros = 0;

		for (const digit of rev.slice(0, 11)) micros = micros * 32 + digits.indexOf(digit);

		return new Date(micros / 1000).toLocaleString();
	}

	async function load() {
		issue = '';
		const { signal } = controller;

		try {
			const result = await procedure<api.ThemeHistoryInput, api.ThemeHistoryOutput>(
				api.ThemeHistoryNsid,
				request,
				signal
			);

			if (signal.aborted) return;

			if (
				result.world !== request.world ||
				result.revision !== request.revision ||
				!Array.isArray(result.history)
			)
				throw new Error('Unconfirmed theme history');
			entries = result.history;
		} catch (error) {
			if (signal.aborted) return;
			issue =
				error instanceof XrpcError && error.error === 'Conflict'
					? 'The World changed. Reload settings to see earlier versions.'
					: 'Earlier versions are unavailable. If you just saved, try again in a moment.';
		}
	}

	onMount(() => {
		void load();

		return () => controller.abort();
	});
</script>

<div class="history">
	{#if issue}
		<p role="alert">{issue}</p>
		<button
			type="button"
			class="m-button m-button--variant_outline m-button--size_sm"
			onclick={load}>Try again</button
		>
	{:else if !entries}
		<p role="status">Loading earlier versions…</p>
	{:else if selected}
		<label class="m-field__root">
			<span class="m-field__label">Earlier theme</span>
			<select value={selected.rev} onchange={(event) => (revision = event.currentTarget.value)}>
				{#each entries as entry, index (entry.rev)}
					<option value={entry.rev}
						>{index + 1}. {themeLabel(entry.theme.preset)} · {date(entry.rev)}</option
					>
				{/each}
			</select>
		</label>
		{@render children(selected.theme)}
		<p class="m-field__help">Restore replaces your draft theme. Save changes to publish it.</p>
		<button
			type="button"
			class="m-button m-button--variant_outline"
			onclick={() => restore(selected.theme)}
		>
			<span class="m-icon" aria-hidden="true">restore</span>Restore theme
		</button>
	{:else}
		<p role="status">No other themes in recent saves for this World profile.</p>
	{/if}
</div>

<style>
	.history {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 12px;
		padding: 16px;
		border: 1px solid var(--line);
		border-radius: var(--radius-lg);
		background: var(--surface-quiet);
	}
	button {
		justify-self: start;
	}
	p {
		margin: 0;
	}
</style>
