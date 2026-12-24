<script lang="ts">
	import { onMount } from 'svelte';
	import { resolve } from '$app/paths';
	import { isString } from '#lib/text.js';
	import { parameters, readSearch, tabs, type Search } from './search.js';

	let { account, filters }: { account: string; filters: Search } = $props();
	const key = $derived(`motet.publicSearches.v1:${account}`);
	const current = $derived(parameters(filters).toString());
	let saved = $state<string[]>([]);
	let issue = $state('');

	function read() {
		const raw = localStorage.getItem(key);

		if (!raw) return [];
		const entries: unknown = JSON.parse(raw);

		if (
			!Array.isArray(entries) ||
			entries.length > 12 ||
			!entries.every((entry): entry is string => isString(entry) && entry.length <= 32768)
		)
			throw new Error('Unreadable searches');

		return [...new Set(entries)];
	}

	onMount(() => {
		try {
			saved = read();
		} catch {
			issue = 'Could not read searches on this device.';
		}
	});

	function change(remove?: string) {
		try {
			const stored = read();
			const next = stored.filter((value) => value !== (remove ?? current));

			if (!remove) next.unshift(current);

			if (next.length > 12) {
				issue = 'Remove a saved search first. You can keep up to 12.';

				return;
			}

			if (next.length) localStorage.setItem(key, JSON.stringify(next));
			else localStorage.removeItem(key);
			saved = next;
			issue = '';
		} catch {
			issue = 'Could not update searches. Check browser storage.';
		}
	}

	function label(search: Search) {
		return [
			tabs[search.kind].label,
			search.q,
			search.world,
			search.by,
			search.character,
			search.lane,
			...search.genre,
			...search.language,
			search.from,
			search.to,
			search.exact ? 'Exact' : '',
			!search.archived ? 'Active only' : '',
			search.spoilers ? 'With spoilers' : '',
			search.sort !== 'relevance' ? search.sort : ''
		]
			.filter(Boolean)
			.join(' · ');
	}
</script>

<div>
	{#if !filters.issue}
		<button
			class="m-button m-button--variant_tonal"
			type="button"
			disabled={saved.includes(current)}
			onclick={() => change()}
		>
			<span class="m-icon" aria-hidden="true">bookmark_add</span>{saved.includes(current)
				? 'Search saved'
				: 'Save this search'}
		</button>
		<p>On this device, for this account.</p>
	{/if}
	{#if issue}<p role="alert">{issue}</p>{/if}
	{#each saved as entry (entry)}
		{@const search = readSearch(new URLSearchParams(entry))}
		<div class="saved">
			<a href={resolve(`/search?${parameters(search)}`)}>{label(search)}</a>
			<button
				type="button"
				class="m-icon-button m-icon-button--variant_standard"
				aria-label="Remove saved search {label(search)}"
				onclick={() => change(entry)}><span class="m-icon" aria-hidden="true">close</span></button
			>
		</div>
	{/each}
</div>

<style>
	p {
		margin: 4px 0 8px;
		color: var(--ink-muted);
		font: 400 13px/18px var(--font-ui);
	}
	.saved {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 8px;
	}
	.saved a {
		color: var(--accent-ink);
		text-decoration: underline;
	}
</style>
