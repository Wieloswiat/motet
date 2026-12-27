<script lang="ts">
	import { SvelteMap } from 'svelte/reactivity';
	import { resolve } from '$app/paths';
	import type { HostedWorld } from '#lib/member-play/api.js';
	import { worldLabel, worldName } from '#lib/motet/world-name.js';
	import type { at_motet_pilot_querydefs as defs } from '@motet/lexicons';
	import type { StoredPreferences } from '#lib/motet/preferences.js';
	import HomeCard from './HomeCard.svelte';

	let {
		worlds,
		reader,
		created,
		memberships = [],
		onprivate,
		following = [],
		directory = []
	}: {
		worlds: defs.World[];
		reader?: StoredPreferences;
		created?: defs.World | null;
		memberships?: HostedWorld[];
		onprivate?: (world: string) => void;
		following?: defs.World[];
		directory?: defs.World[];
	} = $props();

	const groups = $derived.by(() => {
		const known = new Map(directory.map((entry) => [entry.did, entry]));
		const members = new Map(memberships.map((entry) => [entry.did, entry]));
		const posted = new SvelteMap(worlds.map((entry) => [entry.did, entry] as const));
		const watched = new Set(following.map((entry) => entry.did));
		const other = new SvelteMap<string, defs.World>();
		const privateWorlds: HostedWorld[] = [];

		for (const entry of memberships) {
			// Never attach a private role to a public shortcut, even a stale one.
			if (entry.membersOnly) {
				posted.delete(entry.did);
				privateWorlds.push(entry);
			} else if (!posted.has(entry.did)) {
				other.set(entry.did, known.get(entry.did) ?? entry);
			}
		}

		function include(entry: defs.World) {
			if (!members.has(entry.did) && !posted.has(entry.did) && !other.has(entry.did))
				other.set(entry.did, known.get(entry.did) ?? entry);
		}

		if (created) include(created);

		for (const entry of following) include(entry);

		return { privateWorlds, posted, other, watched, members };
	});
</script>

{#snippet card(projected: defs.World, posted: boolean)}
	{@const membership = groups.members.get(projected.did)}
	{@const entry =
		membership && !worldName(projected) && !membership.membersOnly
			? { ...projected, displayName: membership.displayName, handle: membership.handle }
			: projected}
	<div class="tile">
		<HomeCard
			{entry}
			{reader}
			{membership}
			{onprivate}
			note={membership?.membersOnly
				? undefined
				: [
						entry.did === created?.did ? 'Started here' : '',
						posted ? 'Public posts' : '',
						groups.watched.has(entry.did) ? 'Watching' : ''
					]
						.filter(Boolean)
						.join(' · ')}
		/>
		{#if membership?.membersOnly === false && membership.status === 'owner'}
			<a
				class="m-button m-button--variant_tonal m-button--size_sm"
				href={resolve('/w/[world]/manage', { world: encodeURIComponent(entry.did) })}
				data-sveltekit-preload-data="false"
			>
				<span class="m-icon" aria-hidden="true">shield_person</span>
				Manage<span class="m-visually-hidden"> {worldLabel(entry)}</span>
			</a>
		{/if}
	</div>
{/snippet}

{#if groups.privateWorlds.length || groups.posted.size || groups.other.size}
	<div class="cards" class:revealed={memberships.length > 0}>
		{#each groups.privateWorlds as entry (entry.did)}{@render card(entry, false)}{/each}
		{#if groups.posted.size}
			<section aria-label="Worlds with your public posts">
				{#each groups.posted.values() as entry (entry.did)}{@render card(entry, true)}{/each}
			</section>
		{/if}
		{#each groups.other.values() as entry (entry.did)}{@render card(entry, false)}{/each}
	</div>
{/if}

<style>
	.cards {
		display: grid;
		grid-template-columns: repeat(4, minmax(0, 1fr));
		gap: 16px;
	}
	.tile {
		display: flex;
		flex-direction: column;
		gap: 8px;
		min-width: 0;
	}
	.tile > :global(a:first-child) {
		flex: 1;
	}
	.tile > a {
		align-self: start;
	}
	section {
		display: contents;
	}
	@media (max-width: 960px) {
		.cards {
			grid-template-columns: repeat(3, minmax(0, 1fr));
		}
	}
	@media (max-width: 760px) {
		.cards.revealed {
			grid-template-columns: repeat(auto-fit, minmax(min(204px, 100%), 1fr));
			gap: 12px;
		}
		.cards:not(.revealed) {
			display: flex;
			overflow-x: auto;
			margin-inline: -16px;
			padding: 4px 16px 8px;
			scroll-padding-inline: 16px;
			scroll-snap-type: x proximity;
			scrollbar-width: none;
			gap: 12px;
		}
		.tile {
			flex: 0 0 216px;
			scroll-snap-align: start;
		}
	}
</style>
