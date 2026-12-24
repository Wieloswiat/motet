<script lang="ts">
	import WorldNav from '../WorldNav.svelte';
	import SceneRows from './SceneRows.svelte';
	import { resolve } from '$app/paths';
	import { world } from '#lib/motet/world.js';
	import { decodeScene } from './records.js';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();
	let worldParam = $derived(encodeURIComponent(data.world.did));
	const pageRef = { world: 'motet' };
	const scenes = $derived(data.listing.scenes.map((record) => decodeScene(record, data.world.did)));
</script>

<svelte:head>
	<title>Scenes · Motet</title>
</svelte:head>

<div {@attach world(pageRef)} class="m-world__root">
	<main class="m-world__page scenes-page" id="main-content" tabindex="-1">
		<WorldNav world={data.world} current="All scenes" />
		<header class="scene-list-heading">
			<div>
				<h1>Scenes</h1>
			</div>
			{#if data.session}
				<a
					class="m-button m-button--variant_filled"
					href={resolve('/w/[world]/play/new', { world: worldParam })}>Open scene</a
				>
			{:else}
				<a
					class="m-button m-button--variant_outline"
					href={resolve(`/sign-in?returnTo=${encodeURIComponent(`/w/${worldParam}/play/new`)}`)}
				>
					Sign in to open a scene
				</a>
			{/if}
		</header>

		{#if data.listing.scenes.length === 0}
			<p class="empty">No scenes found.</p>
		{:else}
			<SceneRows {scenes} world={data.world.did} actor={data.session?.did} />
		{/if}

		{#if data.listing.cursor}
			<div class="more-row">
				<a
					class="m-button m-button--variant_outline"
					href={resolve(`/w/[world]/play?cursor=${encodeURIComponent(data.listing.cursor)}`, {
						world: worldParam
					})}>More scenes</a
				>
			</div>
		{/if}
	</main>
</div>

<style>
	.scenes-page {
		display: flex;
		flex-direction: column;
		gap: 24px;
		padding-top: 28px;
		max-width: 880px;
	}
	.scene-list-heading {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		justify-content: space-between;
		gap: 12px 16px;
	}
	.scene-list-heading h1 {
		margin: 0;
		font-family: var(--font-display);
		font-weight: var(--display-weight, 600);
		font-size: calc(32px * var(--display-adjust, 1));
		line-height: 1.15;
		color: var(--ink);
	}
	.empty {
		margin: 4px 0 0;
		font-size: 14px;
		color: var(--ink-muted);
	}
	.more-row {
		display: flex;
		justify-content: flex-start;
	}
</style>
