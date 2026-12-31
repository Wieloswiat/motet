<script lang="ts">
	import { resolve } from '$app/paths';
	import { worldLabel } from '#lib/motet/world-name.js';
	import ConvertWorld from '#lib/world-management/ConvertWorld.svelte';
	import GmDesk from '#lib/world-management/GmDesk.svelte';
	import WorldManager from '#lib/world-management/WorldManager.svelte';
	import WorldNav from '../WorldNav.svelte';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();
	let manager = $state<WorldManager>();
	let delegated = $state.raw<PageProps['data']>();
</script>

<svelte:head><title>Manage · {worldLabel(data.world)} · Motet</title></svelte:head>

<div class="m-world__root">
	<main class="m-world__page" id="main-content" tabindex="-1">
		<WorldNav world={data.world} current="Manage" archived={manager?.publicArchive()} />
		<h1 class="m-visually-hidden">Manage World</h1>
		{#if data.session}
			{#key `${data.world.did}/${data.session.did}`}
				{#if delegated === data}
					<GmDesk world={data.world.did} actor={data.session.did} />
					{#if data.conversionEnabled}
						<ConvertWorld world={data.world.did} actor={data.session.did} />
					{/if}
				{:else}
					<WorldManager
						bind:this={manager}
						conversionEnabled={data.conversionEnabled === true}
						world={data.world.did}
						actor={data.session.did}
						onNotOwner={() => (delegated = data)}
					/>
				{/if}
			{/key}
		{:else if !data.sessionUnavailable}
			<p>Sign in to check your GM duties or manage this World.</p>
			<a
				class="m-button m-button--variant_filled"
				href={resolve(`/sign-in?returnTo=${encodeURIComponent(data.returnTo)}`)}>Sign in</a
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
	main > a {
		justify-self: start;
	}
</style>
