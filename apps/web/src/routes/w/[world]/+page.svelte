<script lang="ts">
	import { resolve } from '$app/paths';
	import PinnedAnnouncements from '#lib/campaign/PinnedAnnouncements.svelte';
	import { recordRecentWorld } from '#lib/motet/recent-worlds.js';
	import { worldLabel } from '#lib/motet/world-name.js';
	import PlayerNotes from '#lib/notes/PlayerNotes.svelte';
	import WorldAbout from '#lib/world-management/WorldAbout.svelte';
	import PendingBackup from '#lib/world-creation/PendingBackup.svelte';
	import WorldNav from './WorldNav.svelte';
	import SceneRows from './play/SceneRows.svelte';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();
	const world = $derived(data.world);
	const worldPath = $derived(encodeURIComponent(world.did));
	const actor = $derived(data.session?.did);
	const played = $derived(data.played?.author === actor ? data.played : null);
	const announcement = $derived(world.config?.announcement);

	const groups = $derived(
		Object.groupBy(data.scenes, (scene) =>
			actor && scene.cast.includes(actor) ? 'mine' : 'others'
		)
	);

	$effect(() => {
		recordRecentWorld(world);
	});
</script>

<svelte:head>
	<title>{worldLabel(world)} · Motet</title>
</svelte:head>

{#snippet rail()}
	{#if actor}
		{#if !data.sessionUnavailable}
			<PinnedAnnouncements {actor} world={world.did} membersOnly={false} />
		{/if}
		<PlayerNotes {actor} world={world.did} archived={world.config?.archived} />
		<section class="cards" aria-labelledby="your-characters">
			<h2 id="your-characters">Your characters</h2>
			{#if played}
				{#each played.cards as card (card.rkey)}
					<a
						class="character"
						href={resolve('/w/[world]/characters/[author]/[rkey]', {
							world: worldPath,
							author: encodeURIComponent(actor),
							rkey: card.rkey
						})}
					>
						<span class="m-avatar m-avatar--kind_character m-avatar--size_md" aria-hidden="true"
							>{Array.from(card.name.trim())[0]?.toUpperCase()}</span
						>
						<strong dir="auto">{card.name}</strong>
						<span class="m-meta"
							>{card.sceneCount} public {card.sceneCount === 1 ? 'scene' : 'scenes'}</span
						>
					</a>
				{:else}
					<p>You don’t have any characters here yet.</p>
					{#if !world.config?.archived}<a
							href={resolve('/w/[world]/characters', { world: worldPath })}>Add a character</a
						>{/if}
				{/each}
			{:else}
				<p>Couldn’t load your characters.</p>
			{/if}
			{#if !played || played.more}
				<a href={resolve('/w/[world]/characters?show=mine', { world: worldPath })}
					>All your characters here</a
				>
			{/if}
		</section>
	{/if}
	<nav aria-label="Explore this World">
		{#if world.config?.rules}
			<a href="#table-rules"><span class="m-icon" aria-hidden="true">gavel</span>Table rules</a>
		{/if}
		<a href={resolve('/w/[world]/lore', { world: worldPath })}
			><span class="m-icon" aria-hidden="true">menu_book</span>Browse lore</a
		>
		<a href={resolve('/w/[world]/play?status=closed', { world: worldPath })}
			><span class="m-icon" aria-hidden="true">inventory_2</span>Closed scenes</a
		>
	</nav>
{/snippet}

<div class="m-world__root">
	<main class="m-world__page overview" id="main-content" tabindex="-1">
		<WorldNav {world} current="Overview" />
		<WorldAbout {world} scenesFirst={!!groups.mine} {rail}>
			<section aria-labelledby="scenes-heading">
				<div class="section-heading">
					<h2 id="scenes-heading" class:m-flanked={!!groups.mine}>
						{groups.mine ? 'Your scenes' : 'Scenes'}
					</h2>
					<div class="section-actions">
						<a
							class="m-button m-button--variant_text m-button--size_sm"
							href={resolve('/w/[world]/play', { world: worldPath })}
						>
							<span class="m-icon" aria-hidden="true">forum</span>All scenes
						</a>
						{#if actor && !world.config?.archived}
							<a
								class="m-button m-button--variant_filled m-button--size_sm"
								href={resolve('/w/[world]/play/new', { world: worldPath })}>Open scene</a
							>
						{/if}
					</div>
				</div>
				{#if data.scenesUnavailable}
					<p role="alert">Scenes couldn’t be loaded. Please try again.</p>
				{:else}
					{#if data.invalidScenes}
						<p role="alert">Some scenes couldn’t be shown.</p>
					{/if}
					{#if data.hasMoreScenes}
						<p>Showing the first page only. See All scenes for more.</p>
					{/if}
					{#if data.scenes.length}
						<SceneRows
							scenes={groups.mine ?? data.scenes}
							world={world.did}
							config={world.config}
							{actor}
						/>
					{:else if !data.invalidScenes}
						<p>This World has no public scenes yet.</p>
					{/if}
				{/if}
			</section>
			{#if announcement}
				<section aria-labelledby="owner-heading">
					<h2 id="owner-heading">From the owner</h2>
					<article aria-labelledby="announcement-title">
						<h3 id="announcement-title">
							<span class="m-icon" aria-hidden="true">campaign</span><bdi>{announcement.title}</bdi>
						</h3>
						<p dir="auto">{announcement.body}</p>
					</article>
				</section>
			{/if}
			{#if groups.mine && groups.others}
				<section aria-labelledby="other-heading">
					<h2 id="other-heading">Elsewhere in this World</h2>
					<SceneRows scenes={groups.others} world={world.did} config={world.config} {actor} />
				</section>
			{/if}
		</WorldAbout>
		{#if actor}
			<PendingBackup {actor} world={world.did} />
		{/if}
	</main>
</div>

<style>
	.overview,
	section,
	article,
	nav {
		display: flex;
		flex-direction: column;
		gap: 12px;
		min-width: 0;
	}
	.overview {
		gap: 28px;
		padding-top: 8px;
	}
	.section-heading,
	.section-actions {
		display: flex;
		gap: 12px;
		align-items: baseline;
		justify-content: space-between;
		flex-wrap: wrap;
	}
	.section-actions {
		gap: 8px;
		align-items: center;
	}
	article {
		padding: 16px 18px;
		background-color: var(--surface-quiet);
		border: 1px solid var(--line);
		border-radius: var(--radius-md);
		corner-shape: var(--corner-shape);
	}
	h3 {
		margin: 0;
		display: flex;
		gap: 10px;
		align-items: center;
		font: var(--text-ui-title);
	}
	p {
		margin: 0;
		color: var(--ink-muted);
		font: var(--text-ui-body);
	}
	article p {
		color: var(--ink);
		white-space: pre-wrap;
		font-size: 15px;
		line-height: 1.5;
	}
	nav,
	.cards {
		gap: 4px;
		font-size: 14px;
	}
	nav a,
	.character {
		display: flex;
		gap: 10px;
		align-items: center;
		min-height: 40px;
		padding: 8px;
		margin-inline: -8px;
		border-radius: var(--radius-md);
		text-decoration: none;
		color: var(--ink);
	}
	nav a:hover,
	.character:hover {
		background-color: var(--surface-quiet);
	}
	.character {
		display: grid;
		grid-template-columns: auto minmax(0, 1fr);
		gap: 2px 12px;
	}
	.m-avatar {
		grid-row: span 2;
	}
	.m-meta,
	nav .m-icon {
		color: var(--ink-muted);
	}
</style>
