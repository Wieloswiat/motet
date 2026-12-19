<script lang="ts">
	import { onMount } from 'svelte';
	import { resolve } from '$app/paths';
	import { world } from '#lib/motet/world.js';
	import { readPlaces } from './reading.js';
	import { decodeScene } from './records.js';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();
	let worldParam = $derived(encodeURIComponent(data.world.did));
	const pageRef = { world: 'motet' };
	let mounted = $state(false);

	let places = $derived(
		mounted && data.session
			? readPlaces(data.session.did).filter((entry) => entry.world === data.world.did)
			: []
	);

	// Keep server-rendered links unchanged until hydration completes.
	onMount(() => {
		mounted = true;
	});
</script>

<svelte:head>
	<title>Scenes · Motet</title>
</svelte:head>

<div {@attach world(pageRef)} class="m-world__root">
	<main class="m-world__page scenes-page" id="main-content" tabindex="-1">
		<nav aria-label="World navigation">
			<a
				class="m-button m-button--variant_text m-button--size_sm back-link"
				href={resolve('/w/[world]', { world: worldParam })}
				>{data.world.displayName ?? data.world.handle ?? data.world.did}</a
			>
		</nav>
		<header class="scene-list-heading">
			<div>
				<h1>Scenes</h1>
				<p class="subtitle">Public scenes in this World.</p>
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
			<ul class="scene-list" aria-label="Scenes">
				{#each data.listing.scenes as record (record.uri)}
					{@const scene = decodeScene(record, data.world.did)}
					<li>
						{#if scene}
							{@const saved = places.find((entry) => entry.scene === scene.key)}
							{@const target = { world: worldParam, scene: encodeURIComponent(scene.key) }}
							<a
								class="m-scene-row__root m-scene-row__root--unread_false scene-row"
								href={saved
									? resolve(`/w/[world]/play/[scene]?from=${saved.epoch}:${saved.seq}`, target)
									: resolve('/w/[world]/play/[scene]', target)}
							>
								<span class="m-scene-row__marker" aria-hidden="true"></span>
								<span class="m-scene-row__main m-scene-row__main--unread_false">
									<span class="m-scene-row__title m-scene-row__title--unread_false"
										>{scene.title}</span
									>
									{#if saved}
										<span class="m-scene-row__where"
											>Resume at place {saved.seq + 1} · epoch {saved.epoch} on this device</span
										>
									{/if}
								</span>
								<span class="scene-state">{scene.state}</span>
							</a>
						{:else}
							<div class="m-alert__root m-alert__root--tone_caution m-alert__root--variant_inline">
								<span class="m-icon m-alert__icon" aria-hidden="true">warning</span>
								<div class="m-alert__content">
									<div class="m-alert__description">
										A scene could not be displayed because its record is invalid.
									</div>
								</div>
							</div>
						{/if}
					</li>
				{/each}
			</ul>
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
		max-width: 820px;
	}
	.back-link {
		margin-inline-start: -12px;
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
	.subtitle,
	.empty {
		margin: 4px 0 0;
		font-size: 14px;
		color: var(--ink-muted);
	}
	.scene-list {
		list-style: none;
		margin: 0;
		padding: 0;
		display: flex;
		flex-direction: column;
	}
	.scene-row {
		grid-template-columns: 3px minmax(0, 1fr) auto;
	}
	.scene-state {
		color: var(--ink-muted);
		font-size: 13px;
	}
	.more-row {
		display: flex;
		justify-content: flex-start;
	}
</style>
