<script lang="ts">
	import { resolve } from '$app/paths';
	import Library from '#lib/lore/Library.svelte';
	import { worldLabel } from '#lib/motet/world-name.js';
	import WorldNav from '../WorldNav.svelte';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();
</script>

<svelte:head
	><title
		>{data.create ? 'New lore page' : (data.lore?.current?.title ?? 'Lore')} · {worldLabel(
			data.world
		)} · Motet</title
	></svelte:head
>

<div class="m-world__root">
	<main class="m-world__page" id="main-content" tabindex="-1">
		<WorldNav world={data.world} current="Lore" />
		{#if data.lore}
			{#key `${data.world.did}/${data.session?.did}`}
				<Library
					actor={data.session?.did}
					world={data.world.did}
					lore={data.lore}
					q={data.q}
					create={data.create}
					parent={data.parent}
					version={data.version}
				/>
			{/key}
		{:else}
			<h1>Lore</h1>
			<p role="status">{data.issue}</p>
			<a
				data-sveltekit-reload
				href={resolve('/w/[world]/lore', { world: encodeURIComponent(data.world.did) })}
				>Reload lore</a
			>
		{/if}
	</main>
</div>

<style>
	main {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 24px;
		padding-top: 8px;
	}
	h1 {
		font: 600 28px/34px var(--font-ui);
	}
</style>
