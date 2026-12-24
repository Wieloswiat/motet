<script lang="ts">
	import WorldNav from './WorldNav.svelte';
	import PendingBackup from '#lib/world-creation/PendingBackup.svelte';
	import SceneRows from './play/SceneRows.svelte';
	import { resolve } from '$app/paths';
	import { recordRecentWorld } from '#lib/motet/recent-worlds.js';
	import { world } from '#lib/motet/world.js';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();
	let worldPath = $derived(encodeURIComponent(data.world.did));
	const pageRef = { world: 'motet' };

	$effect(() => {
		recordRecentWorld(
			data.world.handle ?? data.world.did,
			data.world.displayName ?? data.world.handle ?? data.world.did
		);
	});
</script>

<svelte:head>
	<title>{data.world.displayName ?? data.world.handle ?? data.world.did} · Motet</title>
</svelte:head>

<div {@attach world(pageRef)} class="m-world__root">
	<main class="m-world__page overview" id="main-content" tabindex="-1">
		<WorldNav world={data.world} current="Overview" />
		<section aria-labelledby="scenes-heading" class="scenes">
			<div class="section-heading">
				<h2 id="scenes-heading">Scenes</h2>
				<div class="section-actions">
					{#if data.session}
						<a
							class="m-button m-button--variant_filled m-button--size_sm"
							href={resolve('/w/[world]/play/new', { world: worldPath })}>Open scene</a
						>
					{/if}
				</div>
			</div>
			{#if data.scenesUnavailable}
				<div
					class="m-alert__root m-alert__root--tone_danger m-alert__root--variant_inline"
					role="alert"
				>
					<span class="m-icon m-alert__icon" aria-hidden="true">error</span>
					<div class="m-alert__content">
						<div class="m-alert__description">Scenes couldn’t be loaded. Please try again.</div>
					</div>
				</div>
			{:else}
				{#if data.invalidScenes}
					<div
						class="m-alert__root m-alert__root--tone_caution m-alert__root--variant_inline"
						role="alert"
					>
						<span class="m-icon m-alert__icon" aria-hidden="true">warning</span>
						<div class="m-alert__content">
							<div class="m-alert__description">Some scene records are invalid.</div>
						</div>
					</div>
				{/if}
				{#if data.scenes.length > 0}
					<SceneRows scenes={data.scenes} world={data.world.did} actor={data.session?.did} />
				{:else if !data.invalidScenes}
					<p class="empty">This World has no public scenes yet.</p>
				{/if}
				{#if data.hasMoreScenes}<p class="empty">
						More scenes are available in <a href={resolve('/w/[world]/play', { world: worldPath })}
							>all scenes</a
						>.
					</p>{/if}
			{/if}
		</section>
		{#if data.session}
			<PendingBackup actor={data.session.did} world={data.world.did} />
		{/if}
	</main>
</div>

<style>
	.overview {
		display: flex;
		flex-direction: column;
		gap: 24px;
		max-width: 880px;
		padding-top: 28px;
	}
	.scenes {
		display: flex;
		flex-direction: column;
		gap: 12px;
		max-width: 820px;
	}
	.section-heading {
		display: flex;
		gap: 12px;
		align-items: baseline;
		justify-content: space-between;
		flex-wrap: wrap;
	}
	.section-heading h2 {
		margin: 0;
		font-family: var(--font-display);
		font-weight: var(--display-weight);
		font-size: calc(26px * var(--display-adjust, 1));
		line-height: 1.15;
	}
	.section-actions {
		display: flex;
		gap: 8px;
		flex-wrap: wrap;
	}
	.empty {
		margin: 0;
		color: var(--ink-muted);
		font-size: 14px;
		line-height: 1.5;
	}
</style>
