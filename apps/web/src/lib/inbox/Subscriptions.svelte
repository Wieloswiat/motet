<script lang="ts">
	import { resolve } from '$app/paths';
	import { levels, type Subscription, type Save } from './client.js';

	let {
		entries,
		save,
		showWorld = false
	}: { entries: Subscription[]; save: Save; showWorld?: boolean } = $props();
</script>

<ul>
	{#each entries as entry (`${entry.world}/${entry.scene ?? ''}`)}
		{@const { world, scene } = entry}
		{@const name = entry.title || scene || entry.worldName}
		{@const level = levels.find(([id]) => id === entry.level)}
		{@const target = { world: encodeURIComponent(world) }}
		<li>
			<div>
				{#if showWorld && scene}
					<a class="m-field__help" href={resolve('/w/[world]/settings#notifications', target)}
						>{entry.worldName}</a
					>
				{/if}
				<a
					href={scene
						? resolve('/w/[world]/play/[scene]', {
								...target,
								scene: encodeURIComponent(scene)
							})
						: resolve('/w/[world]/settings#notifications', target)}>{name}</a
				>
				<span class="m-field__help">
					{#if entry.following}Watching{/if}
					{#if entry.following && level}
						·
					{/if}
					{#if level}{level[1]}{/if}
				</span>
			</div>
			{#if level}
				<button
					class="m-button m-button--variant_text m-button--size_sm"
					type="button"
					onclick={() => save({ world, scene, level: 'inherit' })}
				>
					{scene ? 'Use World setting' : 'Use defaults'}
				</button>
			{/if}
			{#if entry.following}
				<button
					class="m-button m-button--variant_text m-button--size_sm"
					type="button"
					onclick={() => save({ world, scene, following: false })}>Stop watching</button
				>
			{/if}
		</li>
	{/each}
</ul>

<style>
	ul {
		margin: 0;
		padding: 0;
		list-style: none;
	}
	li {
		display: flex;
		align-items: center;
		flex-wrap: wrap;
		gap: 8px;
		padding-block: 12px;
		border-bottom: 1px solid var(--line);
	}
	div {
		display: grid;
		flex: 1 1 200px;
		gap: 2px;
		min-width: 0;
	}
	a {
		font: 600 13px/18px var(--font-ui);
		color: var(--accent-ink);
		overflow-wrap: anywhere;
	}
</style>
