<script lang="ts">
	import { resolve } from '$app/paths';
	import { world } from '#lib/motet/world.js';
	import Inbox from './Inbox.svelte';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();
	const pageRef = { world: 'motet' };
</script>

<svelte:head><title>Inbox · Motet</title></svelte:head>

<div {@attach world(pageRef)} class="m-page__root">
	<main class="m-page__main" id="main-content" tabindex="-1">
		{#if data.session}
			{#key data.session.did}
				<Inbox did={data.session.did} memberPlayEnabled={data.memberPlayEnabled} />
			{/key}
		{:else}
			<h1>Inbox</h1>
			{#if !data.sessionUnavailable}
				<a class="m-button m-button--variant_tonal" href={resolve('/sign-in?returnTo=/inbox')}
					>Sign in to view your Inbox</a
				>
			{/if}
		{/if}
	</main>
</div>

<style>
	main.m-page__main {
		padding-top: 16px;
	}
</style>
