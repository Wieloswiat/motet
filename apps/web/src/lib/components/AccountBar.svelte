<script lang="ts">
	import { Popover } from '@ark-ui/svelte/popover';
	import { goto, invalidateAll } from '$app/navigation';
	import { resolve } from '$app/paths';
	import type { at_motet_pilot_auth_getsession as getSession } from '@motet/lexicons';
	import ReaderMenu from './ReaderMenu.svelte';

	let {
		session,
		showSignInLink = true
	}: {
		session: getSession.GetSessionOutput | null;
		showSignInLink?: boolean;
	} = $props();

	let open = $state(false);
	let signingOut = $state(false);
	let signOutError = $state('');
	let panelTitle = $derived(session ? 'Account' : 'Reading and appearance');

	async function signOut(): Promise<void> {
		// Revocation invalidates the page before navigation guards can protect unsaved work.
		if (!window.dispatchEvent(new Event('motet:before-sign-out', { cancelable: true }))) return;

		signingOut = true;
		signOutError = '';

		try {
			const response = await fetch('/oauth/sign-out', { method: 'POST' });

			// Even a remote revocation failure clears the local session cookie.
			await invalidateAll();

			if (response.ok) {
				open = false;
				await goto(resolve('/sign-in'));
			} else {
				signOutError = 'Could not revoke the session with your account host.';
			}
		} catch {
			signOutError = 'Could not sign out. Please try again.';
		} finally {
			signingOut = false;
		}
	}
</script>

<div class="account-controls">
	{#if !session && showSignInLink}
		<a class="m-button m-button--variant_text m-button--size_sm" href={resolve('/sign-in')}>
			Sign in
		</a>
	{/if}

	<Popover.Root
		{open}
		onOpenChange={(details) => (open = details.open)}
		lazyMount
		positioning={{ placement: 'bottom-end', gutter: 8 }}
	>
		<Popover.Trigger
			class="m-button m-button--variant_text account-trigger"
			aria-label={session ? 'Account menu' : 'Appearance'}
		>
			{#if session}
				<span aria-hidden="true">{(session.handle[0] ?? '?').toUpperCase()}</span>
			{:else}
				<span class="m-icon" aria-hidden="true">tune</span>
			{/if}
		</Popover.Trigger>
		<Popover.Positioner class="account-anchor">
			<Popover.Content class="m-popover__root account-panel" aria-label={panelTitle}>
				<div class="m-popover__header">
					<Popover.Title class="m-popover__title">
						{panelTitle}
					</Popover.Title>
					<Popover.CloseTrigger
						class="m-button m-button--variant_text m-button--size_sm"
						aria-label={session ? 'Close account menu' : 'Close appearance settings'}
					>
						Close
					</Popover.CloseTrigger>
				</div>
				<div class="m-popover__body">
					{#if session}
						<p class="account-handle">{session.handle}</p>
						<p class="account-did">{session.did}</p>
						<a class="m-page__navItem" href={resolve('/characters')} onclick={() => (open = false)}>
							<span class="m-icon" aria-hidden="true">person</span> Characters
						</a>
						<details class="account-appearance">
							<summary>Appearance</summary>
							<ReaderMenu />
						</details>
						<button
							type="button"
							class="m-button m-button--variant_text m-button--size_sm"
							onclick={signOut}
							disabled={signingOut}
						>
							Sign out
						</button>
					{:else}
						<ReaderMenu />
					{/if}
					{#if signOutError}
						<p role="alert">{signOutError}</p>
					{/if}
				</div>
			</Popover.Content>
		</Popover.Positioner>
	</Popover.Root>
</div>

<style>
	.account-controls {
		display: flex;
		align-items: center;
		gap: 8px;
	}
	:global(.account-trigger) {
		display: inline-grid;
		place-items: center;
		width: 44px;
		height: 44px;
		padding: 0;
		border: 1px solid var(--line);
		border-radius: 50%;
		font-weight: 600;
	}
	:global(.account-anchor) {
		z-index: 65;
	}
	:global(.account-panel) {
		--popover-w: 340px;
	}
	.account-handle,
	.account-did {
		margin: 0;
		overflow-wrap: anywhere;
	}
	.account-did {
		font-size: 13px;
		color: var(--ink-muted);
	}
	.account-appearance {
		padding-block: 4px 8px;
	}
	.account-appearance summary {
		padding-block: 8px;
		cursor: pointer;
		font-weight: 600;
	}
</style>
