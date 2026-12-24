<script lang="ts">
	import { resolve } from '$app/paths';
	import { world } from '#lib/motet/world.js';
	import MemberAccess from '../MemberAccess.svelte';
	import WorldCards from '../WorldCards.svelte';
	import type { PageProps } from './$types';

	let { data }: Pick<PageProps, 'data'> = $props();
	const pageRef = { world: 'motet' };

	let heading = $derived(
		data.mine
			? 'Worlds with your public posts'
			: data.q
				? `Worlds matching “${data.q}”`
				: 'Browse Worlds'
	);

	let filter = $derived(data.mine ? 'mine=1' : `q=${encodeURIComponent(data.q)}`);
</script>

<svelte:head><title>{heading} · Motet</title></svelte:head>

<div {@attach world(pageRef)} class="m-page__root">
	<main class="m-page__main" id="main-content" tabindex="-1">
		<div class="heading">
			<h1>{heading}</h1>
			{#if data.q || data.mine}
				<a class="m-button m-button--variant_text" href={resolve('/search')}>Browse all Worlds</a>
			{/if}
			{#if data.session && data.memberPlayEnabled}<MemberAccess />{/if}
		</div>
		{#if data.mine && !data.session}
			<a
				class="m-button m-button--variant_tonal"
				href={resolve('/sign-in?returnTo=/search%3Fmine%3D1')}>Sign in to see your Worlds</a
			>
		{:else if data.listing === 'invalid'}
			<p role="alert">Check your search or <a href={resolve('/search')}>start again</a>.</p>
		{:else if !data.listing}
			<p role="alert">
				Worlds couldn’t be loaded. <a href={resolve(`/search?${filter}`)} data-sveltekit-reload
					>Try again</a
				>
			</p>
		{:else}
			{#if data.listing.worlds.length}
				<WorldCards worlds={data.listing.worlds} />
			{:else if data.paged}
				<p>No more Worlds.</p>
			{:else if data.q}
				<p>No public Worlds found. Try a name, @handle or DID.</p>
			{:else}
				<p>{data.mine ? 'No public posts yet.' : 'No public Worlds yet.'}</p>
			{/if}
			{#if data.paged || data.listing.cursor}
				<nav aria-label="World pages">
					{#if data.paged}
						<a class="m-button m-button--variant_text" href={resolve(`/search?${filter}`)}
							>First page</a
						>
					{/if}
					{#if data.listing.cursor}
						<a
							class="m-button m-button--variant_outline"
							href={resolve(`/search?${filter}&cursor=${encodeURIComponent(data.listing.cursor)}`)}
						>
							Next page<span class="m-icon" aria-hidden="true">arrow_forward</span>
						</a>
					{/if}
				</nav>
			{/if}
		{/if}
	</main>
</div>

<style>
	main.m-page__main {
		display: flex;
		flex-direction: column;
		align-items: start;
		gap: 24px;
		padding-top: clamp(16px, 3vw, 32px);
	}
	main > :global(ul) {
		width: 100%;
	}
	.heading,
	nav {
		display: flex;
		align-items: center;
		gap: 8px;
		flex-wrap: wrap;
		width: 100%;
	}
	h1 {
		margin: 0 auto 0 0;
		font: 600 22px/30px var(--font-ui);
		overflow-wrap: anywhere;
	}
	p {
		margin: 0;
		color: var(--ink-muted);
	}
</style>
