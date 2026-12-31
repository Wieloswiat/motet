<script lang="ts">
	import { worldLabel } from '#lib/motet/world-name.js';
	import { resolve } from '$app/paths';
	import WorldNav from '../WorldNav.svelte';
	import Away from '#lib/away/Away.svelte';
	import Membership from '#lib/components/Membership.svelte';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();
	let membership = $state<{ key: string; status: string; membersOnly?: boolean }>();
	const name = $derived(worldLabel(data.world));
</script>

<svelte:head><title>Members · {name} · Motet</title></svelte:head>

<div class="m-world__root">
	<main class="m-world__page members" id="main-content" tabindex="-1">
		<WorldNav world={data.world} current="Members" />
		<h1 class="m-world__sceneTitle">Members</h1>
		{#if data.session}
			{@const current = `${data.world.did}/${data.session.did}`}
			{#key current}
				{#if membership?.key === current && membership.status === 'owner'}
					<a
						class="m-button m-button--variant_tonal"
						href={resolve('/w/[world]/manage', { world: encodeURIComponent(data.world.did) })}
					>
						<span class="m-icon" aria-hidden="true">shield_person</span>Manage World
					</a>
				{/if}
				<Membership
					privatePlay={data.conversionEnabled === true}
					archived={data.world.config?.archived}
					world={data.world.did}
					actor={data.session.did}
					onstatus={(status, membersOnly) => (membership = { key: current, status, membersOnly })}
				/>
				{#if membership?.key === current && (membership.status === 'owner' || membership.status === 'member')}
					{#if membership.membersOnly === false}
						{#key membership}
							<Away world={data.world.did} actor={data.session.did} list />
						{/key}
					{/if}
					<a
						class="m-button m-button--variant_outline"
						href={resolve('/w/[world]/play', { world: encodeURIComponent(data.world.did) })}
						>Go to scenes</a
					>
					{#if membership.status === 'member' && membership.membersOnly === false}
						<a
							class="m-button m-button--variant_text"
							href={resolve('/w/[world]/apply', { world: encodeURIComponent(data.world.did) })}
							>Applications</a
						>
					{/if}
				{:else if membership?.key === current && membership.status === 'outside'}
					<a
						class="m-button m-button--variant_text"
						href={resolve('/w/[world]/apply', { world: encodeURIComponent(data.world.did) })}
						>Check application</a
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
		padding-top: 8px;
		overflow-wrap: anywhere;
	}
	.members > a {
		justify-self: start;
	}
</style>
