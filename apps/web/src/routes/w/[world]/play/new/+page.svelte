<script lang="ts">
	import { resolve } from '$app/paths';
	import WorldNav from '../../WorldNav.svelte';
	import NewScene from './NewScene.svelte';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();
	const archived = $derived(data.world.config?.archived);
	const title = $derived(archived ? 'New scenes are paused' : 'Open a scene');
	const back = $derived(resolve('/w/[world]/play', { world: encodeURIComponent(data.world.did) }));
</script>

<svelte:head><title>{title} · Motet</title></svelte:head>

<div class="m-world__root">
	<main class="m-world__page" id="main-content" tabindex="-1">
		<WorldNav world={data.world} current="All scenes" />
		<div class="scene-form">
			<a class="m-button m-button--variant_text m-button--size_sm" href={back}>
				<span class="m-icon" aria-hidden="true">arrow_back</span>Back to scenes
			</a>
			<h1>{title}</h1>
			{#if data.session}
				{#key `${data.world.did}/${data.session.did}/${data.returnTo}`}
					<NewScene {data} player={data.session} />
				{/key}
			{:else if !archived && !data.sessionUnavailable}
				<p>Sign in to open a scene.</p>
				<a
					class="m-button m-button--variant_filled"
					href={resolve(`/sign-in?returnTo=${encodeURIComponent(data.returnTo)}`)}>Sign in</a
				>
			{/if}
		</div>
	</main>
</div>

<style>
	main.m-world__page {
		padding-top: 8px;
	}
	.scene-form {
		max-width: 780px;
		margin-inline: auto;
		padding-top: 24px;
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 24px;
		overflow-wrap: anywhere;
	}
	.scene-form > a {
		justify-self: start;
	}
	h1 {
		margin: 0;
		font: var(--display-weight) calc(30px * var(--display-adjust, 1))/1.15 var(--font-display);
		letter-spacing: var(--display-tracking);
		text-transform: var(--display-case);
	}
</style>
