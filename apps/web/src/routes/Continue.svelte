<script lang="ts">
	import { onMount } from 'svelte';
	import { resolve } from '$app/paths';
	import { at_motet_pilot_getscene } from '@motet/lexicons';
	import { query } from '#lib/api.js';
	import { decodeScene } from './w/[world]/play/records.js';
	import { readPlaces, setPlace, type SavedPlace } from './w/[world]/play/reading.js';

	let { account }: { account: string } = $props();
	let rows = $state<{ place: SavedPlace; summary: ReturnType<typeof loadScene> }[]>([]);
	let removeFailed = $state(false);

	async function loadScene(place: SavedPlace, signal: AbortSignal) {
		const page = await query<at_motet_pilot_getscene.GetSceneOutput>(
			(input, init) => fetch(input, { ...init, signal, credentials: 'omit', cache: 'no-store' }),
			at_motet_pilot_getscene.GetSceneNsid,
			{ actor: place.world, scene: place.scene, cursor: `${place.epoch}:${place.seq}`, limit: 1 }
		);

		const scene = decodeScene(page.scene, place.world);

		if (scene?.key !== place.scene || page.world.did !== place.world)
			throw new Error('Scene mismatch');

		return {
			title: scene.title,
			world: page.world.displayName ?? page.world.handle ?? page.world.did,
			later: page.posts.length > 0
		};
	}

	onMount(() => {
		const controller = new AbortController();
		const signal = AbortSignal.any([controller.signal, AbortSignal.timeout(5000)]);
		rows = readPlaces(account).map((place) => ({ place, summary: loadScene(place, signal) }));

		return () => controller.abort();
	});

	function remove(place: SavedPlace): void {
		removeFailed = !setPlace(account, place.world, place.scene, null);

		if (!removeFailed) rows = rows.filter((row) => row.place !== place);
	}
</script>

{#if rows.length}
	<section aria-labelledby="continue-heading">
		<h2 id="continue-heading">Continue</h2>
		<p>Public scenes saved for this account on this device only.</p>
		<ul>
			{#each rows as { place, summary } (summary)}
				<li>
					{#await summary}
						<p>Loading scene…</p>
					{:then scene}
						<a
							class="m-scene-row__root continue-row"
							href={resolve(`/w/[world]/play/[scene]?from=${place.epoch}:${place.seq}`, {
								world: encodeURIComponent(place.world),
								scene: encodeURIComponent(place.scene)
							})}
						>
							<span
								class="m-scene-row__marker"
								class:m-scene-row__marker--unread_true={scene.later}
								aria-hidden="true"
							></span>
							<span class="m-scene-row__main">
								<span class="m-scene-row__title" class:m-scene-row__title--unread_true={scene.later}
									>{scene.title}</span
								>
								<span class="m-scene-row__where"
									><span>{scene.world}</span><span
										>Resume at place {place.seq + 1} · epoch {place.epoch}</span
									></span
								>
							</span>
							{#if scene.later}<span class="m-scene-row__state">Later posts</span>{/if}
						</a>
					{:catch}
						<p>Scene unavailable.</p>
					{/await}
					<button
						class="m-button m-button--variant_text m-button--size_sm"
						type="button"
						onclick={() => remove(place)}>Remove</button
					>
				</li>
			{/each}
		</ul>
		{#if removeFailed}<p role="alert">Could not remove the saved place from this device.</p>{/if}
	</section>
{/if}

<style>
	section {
		margin-block-start: 40px;
	}
	h2 {
		margin: 0;
		font: 600 20px/28px var(--font-ui);
		color: var(--ink);
	}
	p {
		margin: 4px 0 8px;
		font: 400 14px/20px var(--font-ui);
		color: var(--ink-muted);
	}
	ul {
		margin: 0;
		padding: 0;
		list-style: none;
	}
	li {
		display: grid;
		grid-template-columns: minmax(0, 1fr) auto;
		align-items: center;
		container-type: inline-size;
		min-height: 64px;
		border-block-end: 1px solid var(--line);
	}
	.continue-row {
		grid-template-columns: 3px minmax(0, 1fr) auto;
		box-shadow: none;
		overflow-wrap: anywhere;
	}
	.m-scene-row__state {
		font-size: 13px;
	}
</style>
