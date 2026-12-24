<script lang="ts">
	import { world } from '#lib/motet/world.js';
	import Invitations from './Invitations.svelte';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();
	const pageRef = { world: 'motet' };
</script>

<svelte:head><title>Signup invites · Motet</title></svelte:head>

<div {@attach world(pageRef)} class="m-page__root">
	<main class="m-page__main" id="main-content" tabindex="-1">
		{#key data.operator}
			<Invitations operator={data.operator} />
		{/key}
	</main>
</div>

<style>
	main.m-page__main {
		padding-top: clamp(24px, 5vw, 56px);
		max-width: 860px;
	}
</style>
