<script lang="ts">
	import { resolve } from '$app/paths';
	import { SvelteURLSearchParams } from 'svelte/reactivity';
	import type { Filters } from '#lib/moderation/api.js';
	import { visibility } from '#lib/moderation/reading.js';
	import SafetyReader from '#lib/moderation/SafetyReader.svelte';
	import { entryText } from '../../../characters/safety.js';
	import { worldLabel } from '#lib/motet/world-name.js';
	import WorldNav from '../WorldNav.svelte';
	import WorldListing from './WorldListing.svelte';
	import CharacterTile from './CharacterTile.svelte';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();
	let list = $state(false);
	const world = $derived(encodeURIComponent(data.world.did));

	type Entries = PageProps['data']['listing']['characters'];

	function visibleEntries(entries: Entries, filters?: Filters) {
		if (!filters) return entries;

		return entries.filter(
			(entry) =>
				visibility(filters, {
					author: entry.author,
					text: filters.words.length ? entryText(entry) : ''
				}) === 'show'
		);
	}

	function groups(entries: Entries) {
		return Map.groupBy(
			entries,
			(entry) =>
				entry.card.sheet?.affiliation?.trim() ||
				(data.world.config?.sheetFields ? 'Characters' : 'Unaffiliated')
		);
	}

	function params(mine: boolean, cursor?: string) {
		const values = new SvelteURLSearchParams();

		if (mine) values.set('show', 'mine');

		if (data.q) values.set('q', data.q);

		if (cursor) values.set('cursor', cursor);

		return values;
	}
</script>

<svelte:head><title>Characters · {worldLabel(data.world)} · Motet</title></svelte:head>

{#snippet tiles(entries: Entries)}
	{#each entries as entry (entry.card.uri)}
		<CharacterTile
			{entry}
			world={data.world.did}
			mine={entry.author === data.session?.did}
			{list}
		/>
	{/each}
{/snippet}

{#snippet cards(visible: Entries)}
	{#if !visible.length}
		<p role="status">Characters on this page are hidden by your safety settings.</p>
	{:else if list}
		<div class="rows">
			{@render tiles(visible)}
		</div>
	{:else}
		<div class="grid">
			{#each groups(visible) as [group, entries], i (group)}
				<section aria-labelledby="group-{i}" style:--n={Math.min(entries.length, 3)}>
					<h2 id="group-{i}" dir="auto">{group}</h2>
					{@render tiles(entries)}
				</section>
			{/each}
		</div>
	{/if}
{/snippet}

<div class="m-world__root">
	<main id="main-content" tabindex="-1" class="m-world__page">
		<WorldNav world={data.world} current="Characters" />
		<h1 class="m-visually-hidden">Characters</h1>
		<div class="toolbar">
			<form class="m-field__root" method="get" role="search">
				{#if data.mine}<input type="hidden" name="show" value="mine" />{/if}
				<label class="m-field__label m-visually-hidden" for="find">Find a character</label>
				<div class="m-input__root">
					<button class="m-input__addon" data-side="start" aria-label="Search" type="submit"
						><span class="m-icon" aria-hidden="true">search</span></button
					>
					<input
						class="m-input__control"
						id="find"
						type="search"
						placeholder="Find a character"
						name="q"
						value={data.q}
						maxlength="640"
					/>
				</div>
			</form>
			{#if data.session}
				<nav aria-label="Show">
					{#each [false, true] as mine (mine)}
						<a
							class="m-chip m-chip--kind_filter"
							aria-current={data.mine === mine ? 'page' : undefined}
							href={resolve(`/w/[world]/characters?${params(mine)}`, { world })}
							>{mine ? 'Yours' : 'Everyone'}</a
						>
					{/each}
				</nav>
			{/if}
			<div class="m-segmented__root" role="group" aria-label="View">
				{#each [false, true] as rows (rows)}
					<button
						type="button"
						class="m-segmented__item"
						aria-pressed={list === rows}
						title={rows ? 'List' : 'Cards'}
						aria-label={rows ? 'List' : 'Cards'}
						onclick={() => (list = rows)}
						><span class="m-icon" aria-hidden="true">{rows ? 'view_list' : 'grid_view'}</span
						></button
					>
				{/each}
			</div>
			{#if data.session && !data.world.config?.archived}
				<a
					class="m-button m-button--variant_tonal m-button--size_sm"
					href={resolve('/w/[world]/characters/new', { world })}
				>
					<span class="m-icon" aria-hidden="true">add</span>New character
				</a>
			{/if}
		</div>
		{#if data.session}
			<div class="actions" data-sveltekit-preload-data="false">
				{#if !data.world.config?.archived}
					{#key `${data.world.did}/${data.session.did}`}
						<WorldListing actor={data.session.did} world={data.world.did} />
					{/key}
				{/if}
				<a
					class="m-button m-button--variant_text m-button--size_sm"
					href={resolve('/w/[world]/apply', { world })}
				>
					<span class="m-icon" aria-hidden="true">draft</span>Check application and draft
				</a>
				<a
					class="m-button m-button--variant_text m-button--size_sm"
					href={resolve(`/characters?world=${world}#published`)}
				>
					<span class="m-icon" aria-hidden="true">theater_comedy</span>All your public cards
				</a>
			</div>
		{/if}
		{#if !data.listing.characters.length}
			<p role="status">
				{data.q
					? 'No characters match.'
					: data.paged
						? 'No more characters.'
						: data.mine
							? 'You don’t have any characters here yet.'
							: 'No characters in this World yet.'}
			</p>
		{:else}
			{#key JSON.stringify([data.session?.did, data.world.did])}
				<SafetyReader actor={data.session?.did} page={data.listing} items={data.listing.characters}>
					{#snippet children(items, filters)}
						{#if items}
							{@render cards(visibleEntries(items, filters))}
						{/if}
					{/snippet}
				</SafetyReader>
			{/key}
		{/if}
		{#if data.paged || data.listing.cursor}
			<nav aria-label="Character pages">
				{#if data.paged}<a
						class="m-button m-button--variant_text"
						href={resolve(`/w/[world]/characters?${params(data.mine)}`, { world })}>First page</a
					>{/if}
				{#if data.listing.cursor}<a
						class="m-button m-button--variant_outline"
						href={resolve(`/w/[world]/characters?${params(data.mine, data.listing.cursor)}`, {
							world
						})}>More characters</a
					>{/if}
			</nav>
		{/if}
	</main>
</div>

<style>
	main.m-world__page {
		padding-top: 8px;
		display: flex;
		flex-direction: column;
		gap: 24px;
		overflow-wrap: anywhere;
	}
	.toolbar,
	.actions,
	nav {
		display: flex;
		align-items: center;
		gap: 12px;
		flex-wrap: wrap;
	}
	.actions {
		gap: 4px 12px;
		margin-top: -12px;
	}
	form {
		flex: 1 1 200px;
		max-width: 280px;
	}
	form button {
		border: none;
		background: none;
		cursor: pointer;
		pointer-events: auto;
	}
	nav {
		gap: 8px;
	}
	nav a[aria-current] {
		background-color: var(--accent-soft);
		color: var(--on-accent-soft);
		border-color: transparent;
	}
	.m-segmented__root {
		margin-inline-start: auto;
	}
	.m-segmented__item[aria-pressed='true'] {
		background-color: var(--surface-raised);
		color: var(--ink);
		box-shadow: var(--elevation-1), var(--edge-light);
	}
	.rows {
		border-top: 1px solid var(--line);
	}
	.grid {
		display: grid;
		grid-template-columns: repeat(6, minmax(0, 1fr));
		grid-auto-flow: dense;
		gap: 36px 16px;
	}
	section {
		display: grid;
		grid-column: span var(--n);
		grid-template-columns: subgrid;
		align-content: start;
		gap: 14px 16px;
	}
	h2 {
		grid-column: 1/-1;
		margin: 0;
		padding-bottom: 8px;
		border-bottom: 1px solid var(--line);
		font-family: var(--font-display);
		font-variation-settings: var(--display-axes);
		font-weight: var(--display-weight);
		font-size: calc(19px * var(--display-adjust, 1));
		line-height: 1.25;
		text-transform: var(--display-case);
		letter-spacing: var(--display-tracking);
	}
	p {
		color: var(--ink-muted);
		margin: 0;
	}
	@media (max-width: 1000px) {
		.grid {
			grid-template-columns: repeat(4, minmax(0, 1fr));
		}
	}
	@media (max-width: 720px) {
		.grid {
			grid-template-columns: repeat(3, minmax(0, 1fr));
			gap: 28px 12px;
		}
		section {
			gap: 12px;
		}
		form {
			flex: 1 1 0;
			min-width: 0;
			max-width: none;
		}
		.toolbar nav {
			order: 3;
		}
		.toolbar .m-button {
			order: 4;
			margin-inline-start: auto;
		}
		.toolbar:has(nav) form {
			flex-basis: calc(100% - 120px);
		}
	}
</style>
