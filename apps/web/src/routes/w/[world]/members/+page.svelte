<script lang="ts">
	import { worldLabel } from '#lib/motet/world-name.js';
	import { resolve } from '$app/paths';
	import WorldNav from '../WorldNav.svelte';
	import Membership from '#lib/components/Membership.svelte';
	import { world } from '#lib/motet/world.js';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();
	let memberOf = $state('');
	const pageRef = { world: 'motet' };
	const name = $derived(worldLabel(data.world));
</script>

<svelte:head><title>Members · {name} · Motet</title></svelte:head>

<div {@attach world(pageRef)} class="m-world__root">
	<main class="m-world__page members" id="main-content" tabindex="-1">
		<WorldNav world={data.world} current="Members" />
		<h1 class="m-world__sceneTitle">Members</h1>
		{#if data.session}
			{@const current = `${data.world.did}/${data.session.did}`}
			{#key current}
				<Membership
					world={data.world.did}
					actor={data.session.did}
					onstatus={(status) =>
						(memberOf = status === 'owner' || status === 'member' ? current : '')}
				/>
				{#if memberOf === current}
					<a
						class="m-button m-button--variant_outline"
						href={resolve('/w/[world]/play', { world: encodeURIComponent(data.world.did) })}
						>Go to scenes</a
					>
				{/if}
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
		gap: 24px;
		max-width: 880px;
		padding-top: 28px;
		overflow-wrap: anywhere;
	}
	.members > a {
		justify-self: start;
	}
</style>
