<script lang="ts">
	import { resolve } from '$app/paths';
	import { page } from '$app/state';
	import '../app.css';
	import favicon from '#lib/assets/favicon.svg';
	import AccountBar from '#lib/components/AccountBar.svelte';
	import AccountGuard from '#lib/components/AccountGuard.svelte';
	import WorldSwitcher from '#lib/components/WorldSwitcher.svelte';
	import InboxLink from '#lib/inbox/InboxLink.svelte';
	import SessionUnavailableNotice from '#lib/components/SessionUnavailableNotice.svelte';
	import WorldSearch from './WorldSearch.svelte';
	import type { LayoutProps } from './$types';

	let { children, data }: LayoutProps = $props();
	let onSignIn = $derived(page.route.id === '/sign-in');
</script>

<svelte:head>
	<link rel="icon" href={favicon} />
</svelte:head>

<a class="m-skip-link" href="#main-content">Skip to main content</a>

<AccountGuard active={data.session?.did} />
<header class="site-header">
	<div class="m-chrome__root site-chrome">
		<nav class="m-chrome__island" aria-label="Motet">
			<a class="m-chrome__home" href={resolve('/')} aria-label="Motet home">motet</a>
			{#key page.url.pathname}
				<WorldSwitcher
					actor={data.session?.did}
					memberPlayEnabled={data.memberPlayEnabled && page.route.id !== '/play/continue'}
					current={page.route.id?.startsWith('/w/') ? page.data.world : undefined}
				/>
			{/key}
		</nav>
		<nav class="m-chrome__island" aria-label="Account">
			{#key page.url.pathname}
				<WorldSearch
					query={page.route.id === '/search' ? (page.url.searchParams.get('q') ?? '') : ''}
				/>
			{/key}
			{#if data.session}<InboxLink did={data.session.did} />{/if}
			<AccountBar session={data.session} showSignInLink={!onSignIn} />
		</nav>
	</div>
</header>
{#if data.sessionUnavailable}
	<div class="session-banner">
		<SessionUnavailableNotice />
	</div>
{/if}
{@render children()}

<style>
	.site-header {
		height: var(--chrome-offset, 72px);
	}
	/* The islands float over the page, so its own surface has to reach the top.
	   Pages on the bare canvas already match it. */
	.site-header:has(
		+ :global(
			:is(.m-page__root:not(.m-page__root--ground_canvas), .m-world__root, [data-live-world])
		)
	) {
		margin-bottom: calc(-1 * var(--chrome-offset, 72px));
	}
	.site-header + :global(:is(.m-page__root:not(.m-page__root--ground_canvas), .m-world__root)),
	.site-header + :global([data-live-world] > :is(.m-page__root, .m-world__root)) {
		box-sizing: border-box;
		padding-top: var(--chrome-offset, 72px);
	}
	.session-banner {
		position: relative;
		z-index: 40;
		padding: 8px max(16px, env(safe-area-inset-right, 0px)) 0
			max(16px, env(safe-area-inset-left, 0px));
	}
	/* Demo screens render their own floating corner chrome, so hide the duplicate bar
	   and float the outage banner cleanly below the islands without pushing World backdrops down. */
	:global(body:has(.m-chrome__root:not(.site-chrome))) .site-header {
		display: none;
	}
	:global(body:has(.m-chrome__root:not(.site-chrome))) .session-banner {
		position: fixed;
		top: var(--chrome-offset, 72px);
		inset-inline: 0;
		pointer-events: none;
	}
	:global(body:has(.m-chrome__root:not(.site-chrome))) .session-banner > :global(*) {
		max-width: 1080px;
		margin-inline: auto;
		pointer-events: auto;
		box-shadow: var(--elevation-2);
	}
</style>
