<script lang="ts">
	import { onMount } from 'svelte';
	import { resolve } from '$app/paths';
	import { readRecentWorlds, type RecentWorld } from '#lib/motet/recent-worlds.js';
	import { world } from '#lib/motet/world.js';
	import { worldName } from '#lib/motet/world-name.js';
	import Continue from './Continue.svelte';
	import MemberAccess from './MemberAccess.svelte';
	import WorldCards from './WorldCards.svelte';
	import type { PageProps } from './$types';

	let {
		data
	}: {
		data: Pick<
			PageProps['data'],
			'session' | 'memberPlayEnabled' | 'offerSignup' | 'yours' | 'discover'
		>;
	} = $props();

	let recentWorlds = $state<RecentWorld[]>([]);
	const pageRef = { world: 'motet' };

	// Public group declarations without names still belong in the full directory.
	const featured = $derived(data.discover?.worlds.filter(worldName).slice(0, 8));

	onMount(() => {
		recentWorlds = readRecentWorlds();
	});
</script>

<svelte:head><title>Motet</title></svelte:head>

<div {@attach world(pageRef)} class="m-page__root">
	<main class="m-page__main" id="main-content" tabindex="-1">
		<h1 class="m-visually-hidden">Home</h1>
		{#snippet startWorld()}
			<a class="m-button m-button--variant_text" href={resolve('/new-world')}>
				<span class="m-icon" aria-hidden="true">add</span>Start a World
			</a>
		{/snippet}
		{#if data.session}
			<nav aria-label="Play">
				{#if data.memberPlayEnabled}<MemberAccess />{/if}
				<a class="m-button m-button--variant_text" href={resolve('/characters')}>
					<span class="m-icon" aria-hidden="true">theater_comedy</span>Characters
				</a>
				{@render startWorld()}
			</nav>
			{#key data.session.did}<Continue account={data.session.did} />{/key}
			{#if data.yours?.worlds.length}
				<section aria-labelledby="posted-heading">
					<div class="heading">
						<h2 id="posted-heading">Worlds with your public posts</h2>
						{#if data.yours.cursor}
							<a class="m-button m-button--variant_text" href={resolve('/search?mine=1')}
								>View all</a
							>
						{/if}
					</div>
					<WorldCards worlds={data.yours.worlds} />
				</section>
			{:else if !data.yours}
				<p role="alert">Couldn’t load your public post history.</p>
			{/if}
		{:else if data.offerSignup}
			<nav aria-label="Join Motet">
				<a class="m-button m-button--variant_tonal" href={resolve('/sign-in#signup')}>
					<span class="m-icon" aria-hidden="true">person_add</span>Use an invite code
				</a>
				{@render startWorld()}
			</nav>
		{/if}
		{#if recentWorlds.length}
			<section aria-labelledby="recent-heading">
				<div class="heading">
					<h2 id="recent-heading">Recent Worlds</h2>
					<span>On this device</span>
				</div>
				<ul>
					{#each recentWorlds as entry (entry.actor)}
						<li>
							<a
								class="m-page__navItem"
								href={resolve('/w/[world]', { world: encodeURIComponent(entry.actor) })}
							>
								<span class="m-icon" aria-hidden="true">history</span>
								<span>
									<bdi>{entry.name}</bdi>
									{#if (entry.handle ?? entry.actor) !== entry.name}
										<small>{entry.handle ? `@${entry.handle}` : entry.actor}</small>
									{/if}
								</span>
							</a>
						</li>
					{/each}
				</ul>
			</section>
		{/if}
		<section aria-labelledby="discover-heading">
			<div class="heading">
				<h2 id="discover-heading">Discover</h2>
				{#if !data.session && !data.offerSignup}{@render startWorld()}{/if}
				<a class="m-button m-button--variant_text" href={resolve('/search')}>
					Browse all Worlds<span class="m-icon" aria-hidden="true">arrow_forward</span>
				</a>
			</div>
			{#if !data.discover}
				<p role="alert">
					Couldn’t load public Worlds. <a href={resolve('/')} data-sveltekit-reload>Try again</a>
				</p>
			{:else if featured?.length}
				<WorldCards worlds={featured} />
			{:else if data.discover.worlds.length || data.discover.cursor}
				<p>No named Worlds to show yet.</p>
			{:else}
				<p>No public Worlds yet.</p>
			{/if}
		</section>
	</main>
</div>

<style>
	main.m-page__main {
		display: flex;
		flex-direction: column;
		gap: clamp(24px, 4vw, 48px);
		padding-top: clamp(16px, 3vw, 32px);
	}
	section {
		display: grid;
		gap: 16px;
	}
	.heading,
	nav {
		display: flex;
		align-items: center;
		gap: 8px;
		flex-wrap: wrap;
	}
	h2 {
		margin: 0 auto 0 0;
		font: 600 20px/28px var(--font-ui);
	}
	p,
	.heading > span {
		margin: 0;
		color: var(--ink-muted);
	}
	ul {
		display: grid;
		grid-template-columns: repeat(auto-fill, minmax(min(240px, 100%), 1fr));
		gap: 8px 16px;
		margin: 0;
		padding: 0;
		list-style: none;
	}
	li a {
		overflow-wrap: anywhere;
		background: var(--surface-quiet);
	}
	small {
		display: block;
		font: 400 13px/18px var(--font-ui);
		color: var(--ink-muted);
	}
</style>
