<script lang="ts">
	import { page } from '$app/state';
	import { onMount } from 'svelte';
	import { browserAccounts, notifyAccounts } from './accounts.js';

	// These pages expose account data, private play or unpublished work. Public
	// readers and signed-out tabs don't need a background account check.
	const protectedRoutes = new Set([
		'/',
		'/play/continue',
		'/inbox',
		'/settings',
		'/new-world',
		'/characters',
		'/characters/[rkey]',
		'/w/[world]/characters/new',
		'/w/[world]/apply',
		'/w/[world]/manage',
		'/w/[world]/members',
		'/w/[world]/settings'
	]);

	let { active }: { active?: string } = $props();
	const protectedView = $derived(active && protectedRoutes.has(page.route.id ?? ''));
	let dialog: HTMLDialogElement;
	let locked = $state(false);
	let changing = $state(false);
	let checking = $state(false);
	let issue = $state('');
	let pending: AbortController | undefined;

	// Another browser can't broadcast sign-out here. Wait between completed
	// checks and stop while the player is away or the page is already covered.
	$effect(() => {
		if (!protectedView || locked || changing || checking || document.hidden) return;
		const timer = window.setTimeout(() => void check(), 30_000);

		return () => window.clearTimeout(timer);
	});

	function cancelCheck() {
		pending?.abort();
		checking = false;
	}

	function lock() {
		cancelCheck();
		locked = true;

		if (!dialog.open) dialog.showModal();
	}

	// Clear sensitive views as well as locking input. A modal alone leaves
	// the previous account's messages visible behind it.
	function accountChanged() {
		window.dispatchEvent(new Event('motet:stale-account'));
	}

	function unlock(failure = '') {
		locked = false;
		issue = failure;

		if (!failure) dialog.close();
	}

	// Do not reload over an editor or an owner key. The server independently checks
	// the account on every write, including while this check is in flight.
	async function check(failure = '') {
		if (checking || changing || document.hidden) return;
		const expected = active;
		pending = new AbortController();
		const { signal } = pending;
		checking = true;
		issue = '';

		try {
			const accounts = await browserAccounts(signal);

			if (signal.aborted) return;

			if (expected !== active || accounts[0]?.did !== expected) {
				issue = accounts.length ? 'This tab belongs to another account.' : 'You’re signed out.';
				accountChanged();

				return;
			}

			notifyAccounts(accounts);

			if (!signal.aborted) unlock(failure);
		} catch {
			if (signal.aborted) return;

			if (!expected && !active) {
				unlock();

				return;
			}

			issue = failure
				? 'Could not confirm the change. Check your connection.'
				: 'Could not verify your account. Check your connection.';
			lock();
		} finally {
			if (!signal.aborted) checking = false;
		}
	}

	function suspend() {
		if (protectedView) lock();
		else cancelCheck();
	}

	function resume(restored = false) {
		if ((protectedView || restored) && !locked) lock();
		void check();
	}

	onMount(() => {
		// OAuth returns to a new document without going through the switch button.
		const channel = new BroadcastChannel('motet:account');
		channel.onmessage = ({ data }) => {
			if (data === 'changed') accountChanged();
			else cancelCheck();
			void check();
		};

		channel.postMessage('opened');

		// The browser can still cancel a hard navigation after the cookie changes.
		const leave = () => {
			lock();
			channel.postMessage('changed');
		};

		// The popover can close while the request is in flight. Guard the whole
		// document from new edits after the reader confirmed leaving.
		const begin = () => {
			cancelCheck();
			changing = true;
			issue = '';
			dialog.showModal();
		};

		const end = (event: Event) => {
			changing = false;

			if (event instanceof CustomEvent && event.detail) {
				// A dropped reply can follow a committed change. Only a fresh match
				// permits closing the error and returning to the editor.
				lock();
				channel.postMessage('opened');
				void check(event.detail);
			} else if (!locked) unlock();
		};

		window.addEventListener('motet:changing-account', begin);
		window.addEventListener('motet:account-change-ended', end);
		window.addEventListener('motet:leaving-account', leave);
		window.addEventListener('motet:stale-account', lock);

		return () => {
			pending?.abort();
			window.removeEventListener('motet:changing-account', begin);
			window.removeEventListener('motet:account-change-ended', end);
			window.removeEventListener('motet:stale-account', lock);
			window.removeEventListener('motet:leaving-account', leave);
			channel.close();
		};
	});
</script>

<svelte:window
	onpagehide={suspend}
	onpageshow={(event) => {
		if (event.persisted) resume(true);
	}}
/>
<svelte:document
	onvisibilitychange={() => {
		if (document.hidden) suspend();
		else resume();
	}}
/>

<dialog
	bind:this={dialog}
	aria-labelledby="account-changed"
	closedby={locked || changing ? 'none' : 'closerequest'}
	oncancel={(event) => {
		if (locked || changing) event.preventDefault();
	}}
	onclose={(event) => {
		// The browser can deliver close after Svelte unbinds a departing dialog.
		if (!event.currentTarget.isConnected || event.currentTarget.open) return;

		if (locked || changing) event.currentTarget.showModal();
		else if (document.activeElement === document.body)
			document.querySelector<HTMLElement>('.account-trigger')?.focus();
	}}
>
	<h2 id="account-changed">{changing ? 'Updating accounts…' : 'Check your account'}</h2>
	{#if !changing && issue}<p role="alert">{issue}</p>{/if}
	{#if locked && checking}
		<p role="status">Checking…</p>
	{:else if locked && !changing}
		<p>
			If your account changed, sign in or switch back in another tab. Reloading discards unsaved
			changes.
		</p>
		<div>
			<button class="m-button m-button--variant_filled" type="button" onclick={() => void check()}
				>Check again</button
			>
			<button
				class="m-button m-button--variant_text"
				type="button"
				onclick={() => location.reload()}>Reload</button
			>
		</div>
	{:else if !changing}
		<button class="m-button m-button--variant_text" type="button" onclick={() => dialog.close()}
			>Close</button
		>
	{/if}
</dialog>

<style>
	dialog {
		margin: auto;
		width: min(390px, calc(100vw - 32px));
		padding: 24px;
		background: var(--surface-raised);
		color: var(--ink);
		border: 1px solid var(--line);
		border-radius: var(--radius-lg);
		font: 400 15px/22px var(--font-ui);
	}
	dialog::backdrop {
		background: var(--canvas, Canvas);
	}
	h2 {
		font: 600 20px/28px var(--font-ui);
	}
	p {
		margin-block: 12px;
	}
	div {
		display: flex;
		flex-wrap: wrap;
		gap: 8px;
	}
</style>
