<script lang="ts">
	import { resolve } from '$app/paths';
	import { page } from '$app/state';
	import AccountActions from '#lib/components/AccountActions.svelte';
	import ReaderMenu from '#lib/components/ReaderMenu.svelte';
	import { world } from '#lib/motet/world.js';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();
	const pageRef = { world: 'motet' };
	let copied = $state('');

	async function copy(value: string) {
		try {
			await navigator.clipboard.writeText(value);
			copied = 'Copied.';
		} catch {
			copied = 'Select the text to copy it manually.';
		}
	}
</script>

<svelte:head><title>Settings · Motet</title></svelte:head>

<div {@attach world(pageRef)} class="m-page__root">
	<main class="m-page__main" id="main-content" tabindex="-1">
		<div class="layout">
			<nav class="m-page__panel" aria-labelledby="settings">
				<h1 id="settings">Settings</h1>
				<a class="m-page__navItem" href="#account"
					><span class="m-icon" aria-hidden="true">account_circle</span>Account</a
				>
				<a class="m-page__navItem" href="#appearance"
					><span class="m-icon" aria-hidden="true">tune</span>Reading and appearance</a
				>
			</nav>
			<div class="sections">
				<section aria-labelledby="account">
					<h2 id="account">Account</h2>
					{#if page.url.searchParams.get('revocation') === 'failed'}
						<p role="alert">
							Could not confirm sign-out with your account host. Check your sessions there.
						</p>
					{/if}
					{#if data.session}
						{@const player = data.session}
						{#key player.did}
							<div class="m-page__panel">
								<AccountActions session={player} />
							</div>
							<div class="identity">
								<div><strong>Account ID</strong><br /><code>{player.did}</code></div>
								<div class="buttons">
									{#if player.handle !== 'handle.invalid'}
										<button
											type="button"
											class="m-button m-button--variant_outline m-button--size_sm"
											onclick={() => copy(player.handle)}>Copy handle</button
										>
									{/if}
									<button
										type="button"
										class="m-button m-button--variant_outline m-button--size_sm"
										onclick={() => copy(player.did)}>Copy ID</button
									>
								</div>
							</div>
							{#if copied}<p role="status">{copied}</p>{/if}
							<p>
								Switching affects all Motet tabs in this browser. Signing out of one account leaves
								the others signed in. Saved public drafts and reading places stay here.
							</p>
						{/key}
					{:else if !data.sessionUnavailable}
						<a
							class="m-button m-button--variant_tonal"
							href={resolve('/sign-in?returnTo=/settings')}>Sign in</a
						>
					{/if}
				</section>
				<section aria-labelledby="appearance">
					<h2 id="appearance">Reading and appearance</h2>
					<p>Applies to all accounts in this browser.</p>
					<ReaderMenu />
				</section>
			</div>
		</div>
	</main>
</div>

<style>
	main.m-page__main {
		--page-max: 1000px;
		padding-top: clamp(24px, 5vw, 56px);
	}
	.layout,
	.sections {
		display: grid;
		align-items: start;
		gap: 32px;
	}
	.layout {
		grid-template-columns: minmax(0, 1fr);
	}
	@container (min-width: 720px) {
		.layout {
			grid-template-columns: 252px minmax(0, 1fr);
		}
		nav {
			position: sticky;
			top: calc(var(--chrome-offset, 72px) + 8px);
		}
	}
	h1 {
		margin: 2px 10px 8px;
		font: 600 20px/28px var(--font-ui);
	}
	h2 {
		margin: 0 0 16px;
		font: 600 22px/28px var(--font-ui);
		scroll-margin-top: var(--chrome-offset, 72px);
	}
	p {
		margin: 12px 0;
		color: var(--ink-muted);
	}
	.identity,
	.buttons {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 8px;
	}
	.identity {
		margin-top: 16px;
		justify-content: space-between;
		overflow-wrap: anywhere;
	}
	code {
		font: 400 13px/20px var(--font-mono);
	}
</style>
