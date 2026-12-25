<script lang="ts">
	import {
		at_motet_pilot_searchworlds as directory,
		type at_motet_pilot_querydefs as defs
	} from '@motet/lexicons';
	import { onDestroy } from 'svelte';
	import { query } from '#lib/api.js';
	import LanguagePicker from '#lib/components/motet/LanguagePicker.svelte';
	import { readerFilters, visibility } from '#lib/moderation/reading.js';
	import type { StoredPreferences } from '#lib/motet/preferences.js';
	import { worldName } from '#lib/motet/world-name.js';
	import HomeCard from './HomeCard.svelte';

	let {
		initial,
		reader,
		now
	}: { initial: directory.SearchWorldsOutput; reader?: StoredPreferences; now: number } = $props();

	const filters = readerFilters();
	let page = $state.raw<directory.SearchWorldsOutput>();
	let pending = $state.raw<AbortController>();
	let failed = $state(false);
	let selected = $state<string[]>([]);
	let languages = $state<readonly string[]>([]);
	let recruiting = $state(false);
	const current = $derived(page ?? initial);
	const active = $derived(selected.length || languages.length || recruiting);

	function visible(world: defs.World) {
		const name = worldName(world);

		if (!name) return false;
		const config = world.config;

		const text = [
			name,
			world.handle,
			world.description,
			config?.recruiting?.notice,
			config?.genre,
			config?.pace,
			...(config?.tags ?? [])
		].join(' ');

		return visibility(filters(), { author: world.did, text }) === 'show';
	}

	// Public policy and closing time describe the call. Only the World can confirm a free seat.
	function accepting(entry: defs.World) {
		const call = entry.config?.recruiting;

		return (
			!entry.config?.archived &&
			(entry.joinPolicy === 'open' || entry.joinPolicy === 'approval') &&
			call?.seats !== 0 &&
			(!call?.closesAt || Date.parse(call.closesAt) > now)
		);
	}

	const worlds = $derived(current.worlds.filter(visible));

	const genres = $derived.by(() => {
		const values = [...selected];

		for (const entry of worlds) {
			const genre = entry.config?.genre?.trim();

			if (genre && !values.includes(genre) && values.length < 6) values.push(genre);
		}

		return values;
	});

	const shelves = $derived.by(() => {
		const open: defs.World[] = [];
		const others: defs.World[] = [];

		for (const entry of worlds) {
			if (selected.length && !selected.includes(entry.config?.genre?.trim() ?? '')) continue;

			if (
				languages.length &&
				!languages.includes(entry.config?.language?.toLowerCase().split('-')[0] ?? '')
			)
				continue;

			if (accepting(entry)) open.push(entry);
			else if (!recruiting) others.push(entry);
		}

		return [
			{ title: 'Recruiting now', items: open },
			{ title: 'Public Worlds', items: others }
		].filter((shelf) => shelf.items.length);
	});

	async function next(cursor: string) {
		const controller = new AbortController();
		pending = controller;
		failed = false;

		try {
			const signal = AbortSignal.any([controller.signal, AbortSignal.timeout(5000)]);

			const result = await query<directory.SearchWorldsOutput>(
				(url, init) =>
					fetch(url, {
						...init,
						signal,
						credentials: 'omit',
						cache: 'no-store',
						redirect: 'error'
					}),
				directory.SearchWorldsNsid,
				{ cursor, limit: 24, archived: false }
			);

			if (!controller.signal.aborted) page = result;
		} catch {
			if (!controller.signal.aborted) failed = true;
		} finally {
			pending = undefined;
		}
	}

	onDestroy(() => pending?.abort());
</script>

{#if worlds.length || active || page || initial.cursor}
	<div class="filters">
		{#if genres.length}
			<div role="group" aria-label="Genre">
				{#each genres as genre (genre)}
					{@const on = selected.includes(genre)}
					<button
						class="m-chip m-chip--kind_filter"
						type="button"
						aria-pressed={on}
						onclick={() =>
							(selected = on ? selected.filter((g) => g !== genre) : [...selected, genre])}
					>
						{#if on}<span class="m-icon" aria-hidden="true">check</span>{/if}<bdi>{genre}</bdi
						></button
					>
				{/each}
			</div>
		{/if}
		<div class="language">
			<LanguagePicker
				label="Languages"
				hideLabel
				placeholder="Any language"
				bind:value={languages}
				pid="discover-lang"
			/>
		</div>
		<button
			class="m-chip m-chip--kind_filter"
			type="button"
			aria-pressed={recruiting}
			onclick={() => (recruiting = !recruiting)}
			><span class="m-icon" aria-hidden="true">how_to_reg</span>Recruiting</button
		>
	</div>
{/if}
{#if shelves.length}
	<div class="shelves">
		{#each shelves as shelf (shelf.title)}
			<section style:--columns={Math.min(3, shelf.items.length)}>
				<h3>{shelf.title}</h3>
				{#each shelf.items as entry (entry.did)}<HomeCard {entry} {reader} />{/each}
			</section>
		{/each}
	</div>
{:else if filters() !== undefined}
	{#if active}
		<div class="empty">
			<p role="status">
				{page || current.cursor
					? 'No Worlds on this page match these filters.'
					: 'No Worlds match these filters.'}
			</p>
			<button
				class="m-button m-button--variant_tonal m-button--size_sm"
				type="button"
				onclick={() => {
					selected = [];
					languages = [];
					recruiting = false;
				}}>Clear filters</button
			>
		</div>
	{:else if current.worlds.length || current.cursor}<p>No named Worlds to show yet.</p>
	{:else}<p>No public Worlds yet.</p>{/if}
{/if}
{#if page || current.cursor}
	<nav aria-label="Discover pages">
		{#if page}<button
				class="m-button m-button--variant_text"
				type="button"
				disabled={!!pending}
				onclick={() => {
					page = undefined;
					failed = false;
				}}>First page</button
			>{/if}
		{#if current.cursor}<button
				class="m-button m-button--variant_outline"
				type="button"
				disabled={!!pending}
				onclick={() => current.cursor && next(current.cursor)}
				>{pending ? 'Loading…' : 'Next Worlds'}<span class="m-icon" aria-hidden="true"
					>arrow_forward</span
				></button
			>{/if}
		{#if failed}<p role="alert">Couldn’t load the next page. Try again.</p>{/if}
	</nav>
{/if}

<style>
	.filters,
	[role='group'],
	nav {
		display: flex;
		flex-wrap: wrap;
		gap: 12px 16px;
		align-items: center;
	}
	[role='group'] {
		gap: 8px;
	}
	.m-chip {
		height: auto;
		min-height: 32px;
		max-width: 100%;
		white-space: normal;
		overflow-wrap: anywhere;
	}
	.language {
		flex: 0 1 300px;
		min-width: min(220px, 100%);
	}
	.shelves {
		display: grid;
		grid-template-columns: repeat(3, minmax(0, 1fr));
		gap: 32px 16px;
	}
	section {
		display: grid;
		grid-column: span var(--columns);
		grid-template-columns: subgrid;
		gap: 12px 16px;
		align-content: start;
	}
	h3 {
		grid-column: 1/-1;
		margin: 0;
		font: 600 15px/20px var(--font-ui);
	}
	p {
		margin: 0;
		color: var(--ink-muted);
	}
	.empty {
		display: grid;
		justify-items: start;
		gap: 12px;
		padding: 24px;
		border: 1px dashed var(--line-strong);
		border-radius: var(--radius-lg);
	}
	@media (max-width: 960px) {
		.shelves {
			grid-template-columns: repeat(2, minmax(0, 1fr));
		}
		section {
			grid-column: 1/-1;
		}
	}
	@media (max-width: 760px) {
		.shelves {
			grid-template-columns: minmax(0, 1fr);
		}
	}
</style>
