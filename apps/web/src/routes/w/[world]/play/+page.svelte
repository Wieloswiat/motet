<script lang="ts">
	import { resolve } from '$app/paths';
	import { SvelteURLSearchParams } from 'svelte/reactivity';
	import { onMount } from 'svelte';
	import { playerDid, playerLabels } from '#lib/components/players.js';
	import { worldLabel } from '#lib/motet/world-name.js';
	import WorldNav from '../WorldNav.svelte';
	import PlaceFilter from './PlaceFilter.svelte';
	import SceneRows from './SceneRows.svelte';
	import { decodeScene, type SceneView } from './records.js';
	import { groupScenes, savedScenes, sceneFilters } from './scene-list.js';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();
	const world = $derived(data.world.did);
	const params = $derived({ world: encodeURIComponent(world) });
	const actor = $derived(data.session?.did);
	const locations = $derived(data.world.config?.locations ?? []);
	const arcs = $derived(data.world.config?.arcs ?? []);

	const scenes = $derived(
		data.listing.scenes
			.map((record) => decodeScene(record, world))
			.filter((scene) => scene !== null)
	);

	let mounted = $state(false);
	const places = $derived(savedScenes(world, mounted ? actor : undefined));
	const filters = $derived(sceneFilters(actor, places));
	const query = $derived(new SvelteURLSearchParams(data.returnTo.split('?')[1]));
	const paged = $derived(query.has('cursor') || !!data.listing.cursor);
	let status = $derived(filters.find((filter) => filter.id === query.get('status'))?.id ?? 'all');
	let location = $derived(locations.find((place) => place.id === query.get('location'))?.id ?? '');
	let arc = $derived(arcs.find((place) => place.id === query.get('arc'))?.id ?? '');

	// Counts answer “what would I see if I changed just this filter?”
	const atLocation = (scene: SceneView) => !location || scene.location === location;
	const inArc = (scene: SceneView) => !arc || scene.arc === arc;
	const matching = $derived(scenes.filter((scene) => atLocation(scene) && inArc(scene)));
	const active = $derived(filters.find((filter) => filter.id === status) ?? filters[0]);
	const selected = $derived(scenes.filter(active.matches));
	const visible = $derived(matching.filter(active.matches));
	const groups = $derived(groupScenes(visible, locations));
	const hasRail = $derived(locations.length > 0 || arcs.length > 0);
	let labels = $state.raw<Map<string, string>>();

	onMount(() => {
		mounted = true;
	});

	$effect(() => {
		labels = undefined;
		const account = data.session;

		if (!account) return;
		const controller = new AbortController();

		// One capped lookup per page, independent of the number of location groups.
		const dids = scenes
			.flatMap((scene) => scene.cast.slice(0, 3))
			.filter((did) => did !== account.did && playerDid(did));

		void playerLabels(account.did, dids, controller.signal).then((handles) => {
			if (controller.signal.aborted) return;

			if (account.handle !== 'handle.invalid') handles.set(account.did, account.handle);
			labels = handles;
		});

		return () => controller.abort();
	});

	function assignments(opening: boolean) {
		const values = new SvelteURLSearchParams();

		if (location && (!opening || locations.some((item) => item.id === location && !item.archived)))
			values.set('location', location);

		if (arc && (!opening || arcs.some((item) => item.id === arc && !item.archived)))
			values.set('arc', arc);

		return values;
	}

	const opening = $derived(assignments(true));

	const newScene = $derived(
		opening.size
			? resolve(`/w/[world]/play/new?${opening}`, params)
			: resolve('/w/[world]/play/new', params)
	);

	function pageLink(cursor?: string) {
		const values = assignments(false);

		if (status !== 'all') values.set('status', status);

		if (cursor) values.set('cursor', cursor);

		return values.size
			? resolve(`/w/[world]/play?${values}`, params)
			: resolve('/w/[world]/play', params);
	}
</script>

<svelte:head><title>Scenes · {worldLabel(data.world)} · Motet</title></svelte:head>

<div class="m-world__root">
	<main class="m-world__page" id="main-content" tabindex="-1">
		<WorldNav world={data.world} current="All scenes" />
		<h1 class="m-visually-hidden">Scenes</h1>
		<div class="toolbar">
			<div class="m-scroll-row" role="group" aria-label="Show">
				{#each filters as filter (filter.id)}
					<button
						class="m-chip m-chip--kind_filter"
						type="button"
						aria-pressed={status === filter.id}
						onclick={() => (status = filter.id)}
					>
						<span class="m-icon" aria-hidden="true">{filter.icon}</span>{filter.label}
						<strong>{matching.filter(filter.matches).length}</strong>
					</button>
				{/each}
			</div>
			{#if !data.world.config?.archived}
				{#if data.session}
					<a
						class="m-button m-button--variant_filled create"
						aria-label="Open scene"
						href={newScene}
					>
						<span class="m-icon" aria-hidden="true">add</span><span>Open scene</span>
					</a>
				{:else if !data.sessionUnavailable}
					<a
						class="m-button m-button--variant_outline create"
						aria-label="Sign in to open a scene"
						href={resolve(`/sign-in?returnTo=${encodeURIComponent(newScene)}`)}
					>
						<span class="m-icon" aria-hidden="true">add</span><span>Sign in to open a scene</span>
					</a>
				{/if}
			{/if}
		</div>

		{#if paged}<p role="status">
				Showing {visible.length} of {scenes.length} scenes on this page.
			</p>{/if}
		{#if scenes.length !== data.listing.scenes.length}
			<p class="m-alert__root m-alert__root--tone_caution m-alert__root--variant_inline">
				Some scene records are invalid.
			</p>
		{/if}
		<div class:m-world__layout={hasRail}>
			{#if hasRail}
				<aside class="m-world__rail" aria-label="Board">
					<PlaceFilter
						field="location"
						options={locations}
						scenes={selected.filter(inArc)}
						bind:selected={location}
					/>
					<PlaceFilter
						field="arc"
						options={arcs}
						scenes={selected.filter(atLocation)}
						bind:selected={arc}
					/>
				</aside>
			{/if}
			<div class="sections">
				{#each groups as group, index (group.location?.id ?? '')}
					<section aria-labelledby={locations.length ? `location-${index}` : undefined}>
						{#if locations.length}
							<h2 id="location-{index}">
								<span class="m-icon" aria-hidden="true"
									>{group.location ? 'location_on' : 'forum'}</span
								><bdi>{group.location?.name ?? 'Other scenes'}</bdi>{group.location?.archived
									? ' (archived)'
									: ''}
							</h2>
							{#if group.location?.description}<p class="description" dir="auto">
									{group.location.description}
								</p>{/if}
						{/if}
						<SceneRows
							scenes={group.rows}
							{world}
							{actor}
							{places}
							{labels}
							config={data.world.config}
						/>
					</section>
				{:else}
					<p role="status">{paged ? 'No matching scenes on this page.' : 'No scenes found.'}</p>
				{/each}
				{#if paged}
					<nav aria-label="Scene pages">
						{#if query.has('cursor')}<a class="m-button m-button--variant_text" href={pageLink()}
								>First page</a
							>{/if}
						{#if data.listing.cursor}<a
								class="m-button m-button--variant_outline"
								href={pageLink(data.listing.cursor)}>More scenes</a
							>{/if}
					</nav>
				{/if}
			</div>
		</div>
	</main>
</div>

<style>
	main.m-world__page {
		padding-top: 8px;
		display: flex;
		flex-direction: column;
		gap: 20px;
		overflow-wrap: anywhere;
	}
	.toolbar,
	nav {
		display: flex;
		align-items: center;
		gap: 12px;
	}
	.m-scroll-row {
		flex: 1;
		min-width: 0;
	}
	strong {
		font-weight: 600;
		font-variant-numeric: tabular-nums;
	}
	aside.m-world__rail {
		display: flex;
		gap: 8px;
		margin-bottom: 20px;
	}
	.sections {
		display: flex;
		flex-direction: column;
		min-width: 0;
		gap: 32px;
	}
	h2 {
		margin: 0 0 6px;
		font: var(--display-weight) calc(24px * var(--display-adjust, 1))/1.15 var(--font-display);
		text-transform: var(--display-case);
		letter-spacing: var(--display-tracking);
		font-variation-settings: var(--display-axes);
	}
	h2 .m-icon {
		color: var(--ornament);
		margin-inline-end: 12px;
	}
	p {
		margin: 0;
		font: 14px/20px var(--font-ui);
		color: var(--ink-muted);
	}
	.description {
		font: 15.5px/1.5 var(--font-reading);
		max-width: 68ch;
		margin-bottom: 12px;
	}
	@media (min-width: 1060px) {
		aside.m-world__rail {
			grid-column: 2;
			grid-row: 1;
			flex-direction: column;
			gap: 20px;
			max-height: calc(100dvh - var(--chrome-offset, 72px) - 24px);
			overflow: auto;
		}
	}
	@media (min-width: 761px) {
		.m-scroll-row {
			flex-wrap: wrap;
			overflow: visible;
		}
	}
	@media (max-width: 760px) {
		.create {
			padding-inline: 12px;
		}
		.create span:last-child {
			display: none;
		}
	}
</style>
