<script lang="ts">
	import { onDestroy } from 'svelte';
	import {
		at_motet_pilot_listcharacters as personal,
		at_motet_pilot_listworldcharacters as directory
	} from '@motet/lexicons';
	import { query } from '#lib/api.js';
	import type { Filters } from '#lib/moderation/api.js';
	import { entryText } from '../../../../characters/safety.js';
	import { cardMatches } from '../../../../characters/card.js';
	import CharacterMark from '../../../../characters/CharacterMark.svelte';
	import { portraitUrl } from '../../../../characters/portrait.js';
	import { ownCharacter } from '../[scene]/public-draft.js';
	import { visibleCharacter, type CastCharacter } from '../records.js';
	import { sceneControls } from '../scene-controls.js';

	let {
		actor,
		world,
		cast,
		limit,
		characters,
		add,
		disabled,
		characterCast,
		filters,
		onbrowse
	}: {
		actor: string;
		world: string;
		cast: string[];
		limit: number;
		characters: CastCharacter[];
		add: (role: CastCharacter, handle?: string) => void;
		disabled: boolean;
		characterCast?: boolean;
		filters: Filters | undefined;
		onbrowse?: () => void;
	} = $props();

	type Entry = Pick<directory.Entry, 'author' | 'handle' | 'card'> & { safetyText?: string };

	type Page = { characters: Entry[]; cursor?: string };

	type Source = 'world' | 'mine';

	const controller = new AbortController();
	let source = $state<Source>();
	let loading = $state(false);
	let issue = $state('');
	let search = $state('');
	let paged = $state(false);
	let listing = $state.raw<Page>();
	const full = $derived(cast.length >= limit);
	const term = $derived(search.trim().toLowerCase());
	const selected = $derived(new Set(characters.map(({ uri }) => uri)));

	const visible = $derived(
		listing?.characters.filter((entry) => visibleCharacter(entry, actor, filters))
	);

	const matches = $derived(
		visible?.filter(
			({ author, handle, card }) =>
				!selected.has(card.uri) &&
				`${card.name} ${author} ${handle ? '@' + handle : ''}`.toLowerCase().includes(term)
		)
	);

	onDestroy(() => controller.abort());

	function toggle(next: Source) {
		if (loading || disabled) return;
		source = source === next ? undefined : next;
		search = '';

		if (source === 'world') onbrowse?.();

		if (source) void load();
	}

	async function load(cursor?: string) {
		loading = true;
		issue = '';
		const signal = AbortSignal.any([controller.signal, AbortSignal.timeout(10_000)]);
		const read: typeof fetch = (input, init) => fetch(input, { ...init, signal });

		const account: typeof fetch = (input, init) =>
			read(input, {
				...init,
				mode: 'same-origin',
				cache: 'no-store',
				redirect: 'error',
				headers: { accept: 'application/json', 'X-Motet-Account': actor }
			});

		try {
			// Check support on demand. Hovering over Open scene must not request member data.
			if (characterCast === undefined) {
				const grants = await sceneControls(actor, world, signal);

				if (grants.characterCast !== true) {
					issue = 'This World doesn’t support character assignments.';

					return;
				}
			}

			let page: Page;

			if (source === 'mine') {
				const result = await query<personal.ListCharactersOutput>(
					account,
					personal.ListCharactersNsid,
					{ cursor }
				);

				page = {
					characters: result.characters.map((card) => ({ author: actor, card })),
					cursor: result.cursor
				};
			} else {
				const result = await query<directory.ListWorldCharactersOutput>(
					read,
					directory.ListWorldCharactersNsid,
					{ world, cursor }
				);

				page = {
					characters: result.characters.map((entry) => ({
						author: entry.author,
						handle: entry.handle,
						card: entry.card,
						safetyText: entryText(entry)
					})),
					cursor: result.cursor
				};
			}

			if (
				page.characters.some(
					({ author, card }) =>
						!ownCharacter(author, card.uri) || !cardMatches(card, author, card.rkey)
				)
			)
				throw new Error('Unexpected public character');
			listing = page;
			paged = !!cursor;
		} catch {
			issue = 'Couldn’t load characters. Try again or add a player below.';
		} finally {
			loading = false;
		}
	}
</script>

<div class="sources">
	<button
		class="m-button m-button--variant_outline m-button--size_sm"
		type="button"
		disabled={disabled || loading}
		aria-expanded={source === 'world'}
		onclick={() => toggle('world')}
		><span class="m-icon" aria-hidden="true">theater_comedy</span>World characters</button
	>
	<button
		class="m-button m-button--variant_text m-button--size_sm"
		type="button"
		disabled={disabled || loading}
		aria-expanded={source === 'mine'}
		onclick={() => toggle('mine')}>My characters</button
	>
</div>
{#if source}
	<div class="directory">
		{#if loading}
			<span role="status">Loading characters…</span>
		{:else if issue}
			<p role="alert">{issue}</p>
			<button
				class="m-button m-button--variant_text m-button--size_sm"
				type="button"
				{disabled}
				onclick={() => load()}>Reload characters</button
			>
		{:else if matches}
			{#if full}
				<p role="status">
					All {limit} player slots are taken. Choose a character of a player already in the cast.
				</p>
			{/if}
			<input
				class="m-field__control"
				type="search"
				aria-label="Filter characters on this page"
				placeholder={source === 'mine' ? 'Character name' : 'Character or player'}
				bind:value={search}
				{disabled}
				autocomplete="off"
				onkeydown={(event) => {
					if (event.key === 'Enter') event.preventDefault();
				}}
			/>
			<div class="options">
				{#each matches as { card, author, handle, safetyText } (card.uri)}
					{@const player = author === actor ? 'You' : handle ? `@${handle}` : author}
					<button
						class="pick"
						type="button"
						disabled={disabled || (full && !cast.includes(author))}
						onclick={() => add({ author, uri: card.uri, name: card.name, safetyText }, handle)}
					>
						<span
							class="m-avatar m-avatar--kind_character m-avatar--size_sm portrait"
							aria-hidden="true"
							><CharacterMark name={card.name} src={portraitUrl(author, card)} /></span
						>
						<span><bdi>{card.name}</bdi><small><bdi>{player}</bdi></small></span>
						<span class="m-icon" aria-hidden="true">add</span>
					</button>
				{:else}
					<p role="status">
						{#if term}No matches on this page.
						{:else if listing?.characters.length !== visible?.length}No other characters are visible
							on this page.
						{:else if visible?.length}All characters on this page are assigned.
						{:else if paged}No more characters on this page.
						{:else if source === 'mine'}You haven’t published a character yet.
						{:else}No World characters yet. Try My characters or add a player below.{/if}
					</p>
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
	.sources {
		display: flex;
		flex-wrap: wrap;
		gap: 6px;
	}
	.portrait {
		position: relative;
		overflow: hidden;
	}

	button {
		max-width: 100%;
		white-space: normal;
		justify-self: start;
	}
	button[aria-expanded='true'] {
		background: var(--accent-soft);
		color: var(--on-accent-soft);
	}
	.directory {
		min-width: 0;
		background: var(--surface-raised);
		padding: 12px;
		border: 1px solid var(--line);
		border-radius: var(--radius-md);
	}
	p {
		margin: 4px 0 8px;
	}
	input {
		min-width: 0;
		width: 100%;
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
		overflow-wrap: anywhere;
		background: transparent;
		border: 0;
		color: inherit;
		font: var(--text-ui-body);
		padding: 8px;
		gap: 10px;
		width: 100%;
		cursor: pointer;
	}
	.pick:disabled {
		opacity: 0.65;
		cursor: default;
	}
	.pick:enabled:hover {
		background: var(--surface-quiet);
	}
	small {
		display: block;
		color: var(--ink-muted);
	}
</style>
