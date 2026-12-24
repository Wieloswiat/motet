<script lang="ts">
	import { onDestroy } from 'svelte';
	import { at_motet_pilot_listworldcharacters as directory } from '@motet/lexicons';
	import { query } from '#lib/api.js';
	import { cardMatches } from '../../../../characters/card.js';

	let {
		world,
		cast,
		add,
		disabled
	}: {
		world: string;
		cast: string[];
		add: (did: string, label: string) => void;
		disabled: boolean;
	} = $props();

	const controller = new AbortController();
	let open = $state(false);
	let loading = $state(false);
	let failed = $state(false);
	let search = $state('');
	let paged = $state(false);
	let listing = $state.raw<directory.ListWorldCharactersOutput>();
	const term = $derived(search.trim().toLowerCase());

	const matches = $derived(
		listing?.characters.filter(
			({ author, handle, card }) =>
				!cast.includes(author) &&
				`${card.name} ${handle ? '@' + handle : author}`.toLowerCase().includes(term)
		)
	);

	onDestroy(() => controller.abort());

	async function load(cursor?: string) {
		loading = true;
		failed = false;

		try {
			// The search stays in this tab. The public directory only needs a World and cursor.
			const page = await query<directory.ListWorldCharactersOutput>(
				(input, init) =>
					fetch(input, {
						...init,
						signal: AbortSignal.any([controller.signal, AbortSignal.timeout(8000)])
					}),
				directory.ListWorldCharactersNsid,
				{ world, cursor }
			);

			if (page.characters.some(({ author, card }) => !cardMatches(card, author, card.rkey)))
				throw new Error('Unexpected public character');
			listing = page;
			paged = !!cursor;
		} catch {
			failed = true;
		} finally {
			loading = false;
		}
	}
</script>

<button
	class="m-button m-button--variant_text m-button--size_sm"
	type="button"
	{disabled}
	aria-expanded={open}
	onclick={() => {
		open = !open;
		if (open && !listing && !loading) void load();
	}}><span class="m-icon" aria-hidden="true">theater_comedy</span>Find by character</button
>
{#if open}
	<div class="directory">
		{#if loading}
			<span role="status">Loading characters…</span>
		{:else if failed}
			<p role="alert">Couldn’t load characters. Try a handle or DID.</p>
			<button
				class="m-button m-button--variant_text m-button--size_sm"
				type="button"
				{disabled}
				onclick={() => load()}>Reload characters</button
			>
		{:else if matches}
			<p class="m-field__help">Choose a character from public play to add their player.</p>
			<input
				class="m-field__control"
				type="search"
				aria-label="Filter characters on this page"
				placeholder="Character or player"
				bind:value={search}
				{disabled}
				autocomplete="off"
				onkeydown={(event) => {
					if (event.key === 'Enter') event.preventDefault();
				}}
			/>
			<div class="options">
				{#each matches as entry (entry.card.uri)}
					{@const player = entry.handle ? `@${entry.handle}` : entry.author}
					<button class="pick" type="button" {disabled} onclick={() => add(entry.author, player)}>
						<span class="m-avatar m-avatar--kind_character m-avatar--size_sm" aria-hidden="true"
							>{Array.from(entry.card.name)[0]?.toUpperCase()}</span
						>
						<span><bdi>{entry.card.name}</bdi><small><bdi>{player}</bdi></small></span>
						<span class="m-icon" aria-hidden="true">add</span>
					</button>
				{:else}
					<p role="status">No other players match on this page.</p>
				{/each}
			</div>
			{#if paged}<button
					class="m-button m-button--variant_text m-button--size_sm"
					type="button"
					{disabled}
					onclick={() => load()}>First page</button
				>{/if}
			{#if listing?.cursor}<button
					class="m-button m-button--variant_text m-button--size_sm"
					type="button"
					{disabled}
					onclick={() => load(listing?.cursor)}>Next page</button
				>{/if}
		{/if}
	</div>
{/if}

<style>
	button {
		justify-self: start;
	}
	.directory {
		background: var(--surface-raised);
		padding: 12px;
		border: 1px solid var(--line);
		border-radius: var(--radius-md);
	}
	p {
		margin: 4px 0 8px;
	}
	.options {
		max-height: min(320px, 42vh);
		overflow: auto;
	}
	.pick {
		display: grid;
		grid-template-columns: auto minmax(0, 1fr) auto;
		align-items: center;
		text-align: start;
		background: transparent;
		border: 0;
		color: inherit;
		font: var(--text-ui-body);
		padding: 8px;
		gap: 10px;
		width: 100%;
		cursor: pointer;
	}
	.pick:hover {
		background: var(--surface-quiet);
	}
	small {
		display: block;
		color: var(--ink-muted);
	}
</style>
