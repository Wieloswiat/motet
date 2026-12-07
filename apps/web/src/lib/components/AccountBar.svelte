<script lang="ts">
	import { goto, invalidateAll } from '$app/navigation';
	import { resolve } from '$app/paths';
	import type { at_motet_pilot_auth_getsession as getSession } from '@motet/lexicons';
	import ReaderMenu from './ReaderMenu.svelte';

	let {
		session,
		showSignedOutLabel = false,
		showSignInLink = true
	}: {
		session: getSession.GetSessionOutput | null;
		showSignedOutLabel?: boolean;
		showSignInLink?: boolean;
	} = $props();

	let signingOut = $state(false);
	let signOutError = $state('');

	async function signOut(): Promise<void> {
		signingOut = true;
		signOutError = '';

		try {
			const response = await fetch('/oauth/sign-out', { method: 'POST' });

			// Even a remote revocation failure clears the local session cookie.
			await invalidateAll();

			if (response.ok) {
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
	<ReaderMenu />
	{#if session}
		<span>Signed in as {session.handle}</span>
		<button
			class="m-button m-button--variant_text"
			type="button"
			onclick={signOut}
			disabled={signingOut}
		>
			Sign out
		</button>
	{:else}
		{#if showSignedOutLabel}
			<span class="signed-out">Not signed in</span>
		{/if}
		{#if showSignInLink}
			<a class="m-button m-button--variant_text" href={resolve('/sign-in')}>Sign in</a>
		{/if}
	{/if}
</div>
{#if signOutError}
	<p role="alert">{signOutError}</p>
{/if}

<style>
	.account-controls {
		display: flex;
		align-items: center;
		flex-wrap: wrap;
		gap: 12px;
	}
	.signed-out {
		color: var(--ink-muted);
		font-size: 14px;
	}
</style>
