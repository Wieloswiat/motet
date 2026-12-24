<script lang="ts">
	import { onMount } from 'svelte';
	import { resolve } from '$app/paths';
	import { readPlaces } from './reading.js';
	import type { SceneView } from './records.js';

	let { world, actor, scenes }: { world: string; actor?: string; scenes: (SceneView | null)[] } =
		$props();

	const worldParam = $derived(encodeURIComponent(world));
	let mounted = $state(false);

	const places = $derived(
		mounted && actor ? readPlaces(actor).filter((entry) => entry.world === world) : []
	);

	onMount(() => {
		mounted = true;
	});
</script>

<ul class="scene-list" aria-label="Scenes">
	{#each scenes as scene, index (scene?.key ?? index)}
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
						<span class="m-scene-row__title m-scene-row__title--unread_false">{scene.title}</span>
						{#if saved}
							<span class="m-scene-row__where">Resume at place {saved.seq + 1} on this device</span>
						{/if}
					</span>
					<span class="scene-state">{scene.state}</span>
				</a>
			{:else}
				<div class="m-alert__root m-alert__root--tone_caution m-alert__root--variant_inline">
					<span class="m-icon m-alert__icon" aria-hidden="true">warning</span>
					<div class="m-alert__content">
						<div class="m-alert__description">A scene record is invalid.</div>
					</div>
				</div>
			{/if}
		</li>
	{/each}
</ul>

<style>
	.scene-list {
		list-style: none;
		margin: 0;
		padding: 0;
		display: flex;
		flex-direction: column;
	}
	.scene-row {
		grid-template-columns: 3px minmax(0, 1fr) auto;
		overflow-wrap: anywhere;
	}
	.scene-state {
		color: var(--ink-muted);
		font-size: 13px;
	}
</style>
