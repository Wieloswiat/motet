<script lang="ts">
	import { resolve } from '$app/paths';
	import { page } from '$app/state';
	import '../app.css';
	import favicon from '#lib/assets/favicon.svg';
	import AccountBar from '#lib/components/AccountBar.svelte';
	import SessionUnavailableNotice from '#lib/components/SessionUnavailableNotice.svelte';
	import type { LayoutProps } from './$types';

	let { children, data }: LayoutProps = $props();
	let onHome = $derived(page.url.pathname === resolve('/'));
	let onSignIn = $derived(page.url.pathname === resolve('/sign-in'));
</script>

<svelte:head>
	<link rel="icon" href={favicon} />
</svelte:head>

<a class="m-skip-link" href="#main-content">Skip to main content</a>

{#if !onHome}
	<nav class="account-nav" aria-label="Account">
		<AccountBar session={data.session} showSignInLink={!onSignIn} />
	</nav>
{/if}
{#if data.sessionUnavailable}
	<div class="session-banner">
		<SessionUnavailableNotice />
	</div>
{/if}
{@render children()}

<style>
	.account-nav {
		position: relative;
		z-index: 40;
		display: flex;
		align-items: center;
		justify-content: flex-end;
		gap: 12px;
		padding: 8px max(16px, env(safe-area-inset-right, 0px)) 8px
			max(16px, env(safe-area-inset-left, 0px));
	}
	.session-banner {
		position: relative;
		z-index: 40;
		padding: 8px max(16px, env(safe-area-inset-right, 0px)) 0
			max(16px, env(safe-area-inset-left, 0px));
	}
	/* Demo screens render their own floating corner chrome, so hide the duplicate bar
	   and float the outage banner cleanly below the islands without pushing World backdrops down. */
	:global(body:has(.m-chrome__root)) .account-nav {
		display: none;
	}
	:global(body:has(.m-chrome__root)) .session-banner {
		position: fixed;
		top: var(--chrome-offset, 72px);
		inset-inline: 0;
		pointer-events: none;
	}
	:global(body:has(.m-chrome__root)) .session-banner > :global(*) {
		max-width: 1080px;
		margin-inline: auto;
		pointer-events: auto;
		box-shadow: var(--elevation-2);
	}
</style>
