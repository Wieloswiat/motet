<script lang="ts">
	import { resolve } from '$app/paths';
	import Campaign from '#lib/campaign/Campaign.svelte';
	import { worldLabel } from '#lib/motet/world-name.js';
	import WorldNav from '../WorldNav.svelte';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();
</script>

<svelte:head>
	<title>Campaign · {worldLabel(data.world)} · Motet</title>
	<meta name="referrer" content="no-referrer" />
	<meta name="robots" content="noindex" />
</svelte:head>

<div class="m-world__root">
	<main class="m-world__page" id="main-content" tabindex="-1">
		<WorldNav world={data.world} current="Campaign" />
		{#if data.session}
			{#key `${data.world.did}/${data.session.did}`}
				<Campaign actor={data.session.did} world={data.world.did} membersOnly={false} />
			{/key}
		{:else if !data.sessionUnavailable}
			<p>Sign in as a member to read this campaign.</p>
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
