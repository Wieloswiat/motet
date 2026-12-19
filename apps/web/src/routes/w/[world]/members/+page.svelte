<script lang="ts">
	import { resolve } from '$app/paths';
	import Membership from '#lib/components/Membership.svelte';
	import { world } from '#lib/motet/world.js';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();
	const pageRef = { world: 'motet' };
	const name = $derived(data.world.displayName ?? data.world.handle ?? data.world.did);
</script>

<svelte:head><title>Members · {name} · Motet</title></svelte:head>

<div {@attach world(pageRef)} class="m-world__root">
	<main class="m-world__page members" id="main-content" tabindex="-1">
		<header class="m-world__sceneHeader">
			<a href={resolve('/w/[world]', { world: encodeURIComponent(data.world.did) })}>{name}</a>
			<h1 class="m-world__sceneTitle">Members</h1>
		</header>
		{#if data.session}
			{#key `${data.world.did}/${data.session.did}`}
				<Membership world={data.world.did} actor={data.session.did} />
			{/key}
		{:else if !data.sessionUnavailable}
			<p>Sign in to check invitations for this World.</p>
			<a
				class="m-button m-button--variant_filled"
				href={resolve(`/sign-in?returnTo=${encodeURIComponent(data.returnTo)}`)}>Sign in</a
			>
		{/if}
	</main>
</div>

<style>
	.members {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 16px;
		max-width: 760px;
		padding-top: 28px;
		overflow-wrap: anywhere;
	}
	.members > a {
		justify-self: start;
	}
</style>
