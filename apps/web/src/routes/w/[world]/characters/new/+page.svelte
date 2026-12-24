<script lang="ts">
	import { resolve } from '$app/paths';
	import { worldLabel } from '#lib/motet/world-name.js';
	import CharacterForm from '../../../../characters/CharacterForm.svelte';
	import WorldNav from '../../WorldNav.svelte';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();
	const world = $derived(encodeURIComponent(data.world.did));
</script>

<svelte:head><title>New character · {worldLabel(data.world)} · Motet</title></svelte:head>

<div class="m-world__root">
	<main class="m-world__page" id="main-content" tabindex="-1">
		<WorldNav world={data.world} current="Characters" />
		<div class="create">
			<a
				class="m-button m-button--variant_text m-button--size_sm"
				href={data.context?.scene
					? resolve('/w/[world]/play/[scene]', {
							world,
							scene: encodeURIComponent(data.context.scene)
						})
					: resolve('/w/[world]/characters', { world })}
			>
				<span class="m-icon" aria-hidden="true">arrow_back</span>{data.context?.scene
					? 'Back to scene'
					: 'Characters'}
			</a>
			{#key JSON.stringify([data.player.did, data.context])}
				<CharacterForm standalone player={data.player} context={data.context} />
			{/key}
		</div>
	</main>
</div>

<style>
	main.m-world__page {
		padding-top: 8px;
	}
	.create {
		max-width: 780px;
		margin: 24px auto 64px;
	}
	a {
		margin-bottom: 16px;
	}
</style>
