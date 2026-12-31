<script lang="ts">
	import { resolve } from '$app/paths';
	import { getAbortSignal } from 'svelte';
	import { at_motet_pilot_listscenes as list } from '@motet/lexicons';
	import { query } from '#lib/api.js';
	import SafetyReader from '#lib/moderation/SafetyReader.svelte';
	import { visibility } from '#lib/moderation/reading.js';
	import { decodeScene } from '../../routes/w/[world]/play/records.js';
	import SceneRows from '../../routes/w/[world]/play/SceneRows.svelte';

	let { world, actor, archived }: { world: string; actor: string; archived: boolean } = $props();
	const params = $derived({ world: encodeURIComponent(world) });
	let cursor = $state<string>();
	let listing = $state.raw<list.ListScenesOutput>();
	let failed = $state(false);

	$effect(() => {
		const signal = getAbortSignal();
		listing = undefined;
		failed = false;
		void query<list.ListScenesOutput>(
			(url, init) => fetch(url, { ...init, signal }),
			list.ListScenesNsid,
			{ actor: world, cursor, limit: 20 }
		)
			.then((page) => {
				if (!signal.aborted) listing = page;
			})
			.catch(() => {
				if (!signal.aborted) failed = true;
			});
	});
</script>

<section aria-label="Open scenes" data-sveltekit-preload-data="false">
	<div class="row">
		<h3>{archived ? 'Paused scenes' : 'Open scenes'}</h3>
		<a
			class="m-button m-button--variant_text m-button--size_sm"
			href={resolve('/w/[world]/play', params)}>All scenes</a
		>
		{#if !archived}
			<a
				class="m-button m-button--variant_outline m-button--size_sm"
				href={resolve('/w/[world]/play/new', params)}
				><span class="m-icon" aria-hidden="true">add</span>Open scene</a
			>
		{/if}
	</div>
	{#if listing}
		<SafetyReader {actor} items={listing.scenes}>
			{#snippet children(records, filters)}
				{#if records}
					{@const open = records.flatMap((record) => {
						const scene = decodeScene(record, world);
						return scene?.state === 'open' &&
							visibility(filters, { author: world, text: scene.title, record: record.value }) ===
								'show'
							? [scene]
							: [];
					})}
					{#if open.length}
						<SceneRows {actor} {world} scenes={open} />
					{:else}
						<p class="m-field__help">No open scenes to show on this page.</p>
					{/if}
				{/if}
			{/snippet}
		</SafetyReader>
		<div class="row">
			{#if cursor}
				<button
					type="button"
					class="m-button m-button--variant_text"
					onclick={() => (cursor = undefined)}>First page</button
				>
			{/if}
			{#if listing.cursor && listing.cursor !== cursor}
				<button
					type="button"
					class="m-button m-button--variant_text"
					onclick={() => (cursor = listing?.cursor)}>Next page</button
				>
			{/if}
		</div>
	{:else if failed}
		<p role="alert">Couldn’t load scenes. Try All scenes.</p>
	{:else}
		<p role="status">Checking scenes…</p>
	{/if}
</section>

<style>
	.row {
		display: flex;
		align-items: center;
		flex-wrap: wrap;
		gap: 8px;
	}
	h3 {
		margin-right: auto;
	}
</style>
