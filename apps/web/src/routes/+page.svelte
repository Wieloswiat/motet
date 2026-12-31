<script lang="ts">
	import { flushSync, onMount } from 'svelte';
	import { resolve } from '$app/paths';
	import { readRecentWorlds, watchHistory, type RecentWorld } from '#lib/motet/recent-worlds.js';
	import { world } from '#lib/motet/world.js';
	import SafetyReader from '#lib/moderation/SafetyReader.svelte';
	import { setActivityVisit } from '#lib/activity/automatic.svelte.js';
	import { subscribeAccounts } from '#lib/components/accounts.js';
	import { setCardReaders } from './HomeCard.svelte';
	import HomeDiscover from './HomeDiscover.svelte';
	import HomeYours from './HomeYours.svelte';
	import Continue from './Continue.svelte';
	import MemberAccess from './MemberAccess.svelte';

	import type { PageProps } from './$types';

	let {
		data
	}: {
		data: Pick<
			PageProps['data'],
			'session' | 'memberPlayEnabled' | 'offerSignup' | 'yours' | 'discover'
		> &
			Partial<Pick<PageProps['data'], 'reader' | 'worldReaders' | 'now'>>;
	} = $props();

	let recentWorlds = $state<RecentWorld[]>([]);
	const pageRef = { world: 'motet' };

	let left = $state(false);

	setActivityVisit({ fresh: true });

	setCardReaders(() => data.worldReaders ?? []);

	// Home can leave and return repeatedly, including from the back/forward cache.
	onMount(() => {
		const controller = new AbortController();

		const leave = () =>
			flushSync(() => {
				left = true;
			});

		for (const event of [
			'motet:changing-account',
			'motet:account-check-failed',
			'motet:stale-account',
			'motet:leaving-account',
			'pagehide'
		]) {
			window.addEventListener(event, leave, { signal: controller.signal });
		}

		const unsubscribe = subscribeAccounts((accounts) => {
			if (accounts[0]?.did !== data.session?.did) {
				leave();

				return;
			}

			if (!left || document.hidden) return;
			recentWorlds = readRecentWorlds();
			left = false;
		});

		return () => {
			controller.abort();
			unsubscribe();
		};
	});

	const account = $derived(left ? undefined : data.session?.did);

	onMount(() =>
		watchHistory(() => {
			recentWorlds = readRecentWorlds();
		})
	);
</script>

<svelte:head><title>Motet</title></svelte:head>

<div {@attach world(pageRef)} class="m-page__root">
	<main class="m-page__main" id="main-content" tabindex="-1">
		<h1 class="m-visually-hidden">Home</h1>
		{#snippet startWorld()}
			<a
				class="m-button m-button--variant_text"
				data-sveltekit-preload-data="false"
				href={resolve('/new-world')}
			>
				<span class="m-icon" aria-hidden="true">add</span>Start a World
			</a>
		{/snippet}
		{#key account}
			<SafetyReader actor={account}>
				{#if account}
					<Continue {account} reader={data.reader} memberPlayEnabled={data.memberPlayEnabled} />
					<section id="roles" aria-labelledby="yours-heading">
						<div class="heading">
							<h2 id="yours-heading">Your Worlds</h2>
							<nav aria-label="Play">
								{#if data.memberPlayEnabled}<MemberAccess />{/if}
								<a
									class="m-button m-button--variant_text"
									data-sveltekit-preload-data="false"
									href={resolve('/characters')}
									><span class="m-icon" aria-hidden="true">theater_comedy</span>Characters</a
								>
								{@render startWorld()}
							</nav>
						</div>
						<HomeYours
							{account}
							memberPlayEnabled={data.memberPlayEnabled}
							reader={data.reader}
							worlds={data.yours?.worlds ?? []}
							directory={data.discover?.worlds ?? []}
						/>
						{#if data.yours?.cursor}<a
								class="m-button m-button--variant_text"
								href={resolve('/search?mine=1')}>All Worlds with your public posts</a
							>
						{:else if !data.yours}<p role="alert">Couldn’t load your public post history.</p>{/if}
					</section>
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
				<section class="discover" aria-labelledby="discover-heading">
					<div class="heading">
						<h2 id="discover-heading">Discover</h2>
						{#if !data.session && !data.offerSignup}{@render startWorld()}{/if}
						<a class="m-button m-button--variant_text" href={resolve('/search')}>
							Browse all Worlds<span class="m-icon" aria-hidden="true">arrow_forward</span>
						</a>
					</div>
					{#if left}
						<a href={resolve('/')} data-sveltekit-reload>Reload Home</a>
					{:else if !data.discover}
						<p role="alert">
							Couldn’t load public Worlds. <a href={resolve('/')} data-sveltekit-reload>Try again</a
							>
						</p>
					{:else}
						{#key data.discover}<HomeDiscover
								initial={data.discover}
								reader={data.reader}
								now={data.now ?? Date.now()}
							/>{/key}
					{/if}
				</section>
			</SafetyReader>
		{/key}
	</main>
</div>

<style>
	main.m-page__main {
		display: flex;
		flex-direction: column;
		gap: 48px;
		padding-top: 18px;
	}
	section {
		display: flex;
		flex-direction: column;
		gap: 16px;
	}
	.discover {
		gap: 20px;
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
