<script lang="ts">
	import type { at_motet_pilot_querydefs as defs } from '@motet/lexicons';
	import type { StoredPreferences } from '#lib/motet/preferences.js';
	import HomeCard from './HomeCard.svelte';

	let {
		worlds,
		reader,
		created,
		following = [],
		directory = []
	}: {
		worlds: defs.World[];
		reader?: StoredPreferences;
		created?: defs.World | null;
		following?: defs.World[];
		directory?: defs.World[];
	} = $props();

	const groups = $derived.by(() => {
		const known = new Map(directory.map((entry) => [entry.did, entry]));
		const posted = new Map(worlds.map((entry) => [entry.did, entry]));
		const watched = new Map(following.map((entry) => [entry.did, entry]));
		const other: defs.World[] = [];

		if (created && !posted.has(created.did)) other.push(known.get(created.did) ?? created);

		for (const entry of watched.values()) {
			if (!posted.has(entry.did) && created?.did !== entry.did)
				other.push(known.get(entry.did) ?? entry);
		}

		return { other, watched };
	});
</script>

{#snippet card(entry: defs.World, posted: boolean)}
	<HomeCard
		{entry}
		{reader}
		note={[
			entry.did === created?.did ? 'Started here' : '',
			posted ? 'Public posts' : '',
			groups.watched.has(entry.did) ? 'Watching' : ''
		]
			.filter(Boolean)
			.join(' · ')}
	/>
{/snippet}

{#if worlds.length || groups.other.length}
	<div class="cards">
		{#if worlds.length}
			<section aria-label="Worlds with your public posts">
				{#each worlds as entry (entry.did)}{@render card(entry, true)}{/each}
			</section>
		{/if}
		{#each groups.other as entry (entry.did)}{@render card(entry, false)}{/each}
	</div>
{/if}

<style>
	.cards {
		display: grid;
		grid-template-columns: repeat(4, minmax(0, 1fr));
		gap: 16px;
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
		.cards {
			display: flex;
			overflow-x: auto;
			margin-inline: -16px;
			padding: 4px 16px 8px;
			scroll-padding-inline: 16px;
			scroll-snap-type: x proximity;
			scrollbar-width: none;
			gap: 12px;
		}
		.cards :global(a) {
			flex: 0 0 216px;
			scroll-snap-align: start;
		}
	}
</style>
