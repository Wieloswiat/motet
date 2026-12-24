<script lang="ts">
	import { resolve } from '$app/paths';
	import { MediaQuery } from 'svelte/reactivity';
	import { world } from '#lib/motet/world.js';
	import MemberAccess from '../MemberAccess.svelte';
	import WorldCards from '../WorldCards.svelte';
	import Filters from './Filters.svelte';
	import Matches from './Matches.svelte';
	import SafetyReader from '#lib/moderation/SafetyReader.svelte';
	import SavedSearches from './SavedSearches.svelte';
	import { kinds, parameters, queryText, tabs } from './search.js';
	import type { PageProps } from './$types';

	let {
		data
	}: {
		data: Pick<
			PageProps['data'],
			'filters' | 'groups' | 'mine' | 'paged' | 'yours' | 'session' | 'memberPlayEnabled'
		>;
	} = $props();

	const pageRef = { world: 'motet' };
	const filters = $derived(data.filters);
	const yours = $derived(data.yours && data.yours !== 'invalid' ? data.yours.worlds : []);

	const heading = $derived(
		data.mine
			? 'Worlds with your public posts'
			: filters.kind !== 'worlds'
				? 'Search'
				: filters.q
					? `Worlds matching “${filters.q}”`
					: 'Browse Worlds'
	);

	const wide = new MediaQuery('(min-width: 930px)', false);
	let open = $derived(wide.current || Boolean(filters.issue));

	const count = $derived(
		filters.genre.length +
			[
				filters.world,
				filters.by,
				filters.character,
				filters.lane,
				filters.from,
				filters.to,
				filters.language.length,
				filters.exact,
				!filters.archived,
				filters.spoilers
			].filter(Boolean).length
	);

	const order = ['all', ...kinds] as const;
</script>

<svelte:head><title>{heading} · Motet</title></svelte:head>

<div {@attach world(pageRef)} class="m-page__root">
	<main class="m-page__main" id="main-content" tabindex="-1">
		<div class="heading">
			<h1 class:m-visually-hidden={heading === 'Search'}>{heading}</h1>
			{#if data.mine || (filters.kind === 'worlds' && (filters.q || count))}
				<a class="m-button m-button--variant_text" href={resolve('/search')}>Browse all Worlds</a>
			{/if}
			{#if data.session && data.memberPlayEnabled}<MemberAccess />{/if}
		</div>
		{#if data.mine}
			{#if !data.session}
				<a
					class="m-button m-button--variant_tonal"
					href={resolve('/sign-in?returnTo=/search%3Fmine%3D1')}>Sign in to see your Worlds</a
				>
			{:else if data.yours === 'invalid'}
				<p role="alert">
					Check your search or <a href={resolve('/search?mine=1')}>start again</a>.
				</p>
			{:else if !data.yours}
				<p role="alert">
					Worlds couldn’t be loaded. <a href={resolve('/search?mine=1')} data-sveltekit-reload
						>Try again</a
					>
				</p>
			{:else}
				{#if yours.length}<WorldCards worlds={yours} />{:else}<p>
						{data.paged ? 'No more Worlds.' : 'No public posts yet.'}
					</p>{/if}
				{#if data.paged || data.yours.cursor}
					<nav aria-label="World pages">
						{#if data.paged}<a
								class="m-button m-button--variant_text"
								href={resolve('/search?mine=1')}>First page</a
							>{/if}
						{#if data.yours.cursor}
							<a
								class="m-button m-button--variant_outline"
								href={resolve(`/search?mine=1&cursor=${encodeURIComponent(data.yours.cursor)}`)}
								>Next page<span class="m-icon" aria-hidden="true">arrow_forward</span></a
							>
						{/if}
					</nav>
				{/if}
			{/if}
		{:else}
			<form method="get" action={resolve('/search')} role="search" aria-label="Public records">
				<div class="tools">
					<div class="m-input__root query">
						<input
							type="search"
							name="q"
							class="m-input__control"
							aria-label="Search public records"
							placeholder="Search public records"
							value={queryText(filters)}
							maxlength="2048"
							autocomplete="off"
						/>
						<button
							class="m-icon-button m-icon-button--variant_standard"
							type="submit"
							aria-label="Search"><span class="m-icon" aria-hidden="true">search</span></button
						>
					</div>
					<button
						type="button"
						class="m-button m-button--variant_outline"
						aria-expanded={open}
						aria-controls="filters"
						onclick={() => (open = !open)}
					>
						<span class="m-icon" aria-hidden="true">tune</span>Filters
						{#if count}<span class="m-count">{count}</span>{/if}
					</button>
				</div>
				<input type="hidden" name="kind" value={filters.kind} />
				<nav class="m-tabs__root" aria-label="Result types">
					{#each order as kind (kind)}
						{@const tab = tabs[kind]}
						{@const group = data.groups.find((g) => g.kind === kind)}
						<a
							class="m-tabs__tab"
							aria-current={filters.kind === kind ? 'page' : undefined}
							href={resolve(`/search?${parameters(filters, kind)}`)}
						>
							<span class="m-icon" aria-hidden="true">{tab.icon}</span>{tab.label}
							{#if group && !group.error && !data.paged}<span class="count"
									>{group.worlds?.length ?? group.hits?.length}{group.cursor ? '+' : ''}</span
								>{/if}
						</a>
					{/each}
				</nav>
				<div class="body">
					<aside
						id="filters"
						aria-label="Filters"
						class="m-page__panel"
						hidden={!open}
						oninvalidcapture={() => (open = true)}
					>
						{#key filters}
							<Filters {filters} worlds={yours} />
						{/key}
						{#if data.session}
							{#key data.session.did}<SavedSearches account={data.session.did} {filters} />{/key}
						{/if}
					</aside>
					<section class="results" aria-label="Results">
						{#if filters.issue}
							<p role="alert">{filters.issue}</p>
						{:else}
							<SafetyReader actor={data.session?.did}><Matches {data} /></SafetyReader>
						{/if}
					</section>
				</div>
			</form>
		{/if}
	</main>
</div>

<style>
	main.m-page__main,
	form,
	.results {
		display: flex;
		flex-direction: column;
		gap: 20px;
		min-width: 0;
		overflow-wrap: anywhere;
	}
	main.m-page__main {
		padding-top: clamp(16px, 3vw, 32px);
	}
	.heading,
	.tools,
	.body,
	nav {
		display: flex;
		align-items: center;
		gap: 8px;
		flex-wrap: wrap;
	}
	.heading:not(:has(> :not(.m-visually-hidden))) {
		margin-bottom: -20px;
	}
	h1 {
		margin: 0 auto 0 0;
		font: 600 22px/30px var(--font-ui);
	}
	.tools {
		--control-h: 48px;
		flex-wrap: nowrap;
		gap: 12px;
	}
	.query {
		flex: 1;
		min-width: 0;
		font-size: 16px;
	}
	.query input {
		font-size: 16px;
		padding-inline-start: 4px;
		min-width: 0;
	}
	.query button {
		order: -1;
		margin-left: 4px;
	}
	.m-tabs__root {
		margin-inline: -12px;
		gap: 0;
		flex-wrap: nowrap;
		overflow-x: auto;
	}
	:global([data-hide-counts='on']) .count {
		display: none;
	}
	.count {
		font-weight: 500;
		color: var(--ink-muted);
	}
	.body {
		align-items: start;
		gap: 24px 32px;
	}
	aside.m-page__panel {
		flex: 0 0 min(100%, 340px);
		min-width: 0;
		gap: 20px;
		padding: 20px;
	}
	aside[hidden] {
		display: none;
	}
	.results {
		flex: 1 1 420px;
		gap: 28px;
	}
	@media (max-width: 929px) {
		aside.m-page__panel {
			flex-basis: 100%;
		}
	}
	@media (max-width: 440px) {
		.tools {
			gap: 6px;
		}
		.tools .m-button {
			padding-inline: 10px;
		}
		.tools .m-button .m-icon {
			display: none;
		}
	}
</style>
