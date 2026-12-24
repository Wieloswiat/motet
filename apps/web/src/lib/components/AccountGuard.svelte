<script lang="ts">
	import { onMount } from 'svelte';
	import { browserAccounts, notifyAccounts } from './accounts.js';

	let { active }: { active?: string } = $props();
	let dialog: HTMLDialogElement;
	let locked = $state(false);
	let changing = $state(false);
	let checking = $state(false);
	let issue = $state('');
	let pending: AbortController | undefined;

	function lock() {
		pending?.abort();
		checking = false;
		locked = true;

		if (!dialog.open) dialog.showModal();
	}

	// Clear sensitive views as well as locking input. A modal alone leaves
	// the previous account's messages visible behind it.
	function accountChanged() {
		window.dispatchEvent(new Event('motet:stale-account'));
	}

	function unlock() {
		locked = false;

		if (!changing) dialog.close();
	}

	// Do not reload over an editor or an owner key. The server independently checks
	// the account on every write, including while this check is in flight.
	async function check() {
		pending?.abort();
		pending = new AbortController();
		const { signal } = pending;
		checking = true;
		issue = '';

		try {
			const accounts = await browserAccounts(signal);

			if (signal.aborted) return;

			if (accounts[0]?.did !== active) {
				if (dialog.open) issue = 'This tab still belongs to another account.';
				accountChanged();
			} else {
				notifyAccounts(accounts);
				unlock();
			}
		} catch {
			if (signal.aborted) return;

			if (!active) {
				unlock();

				return;
			}

			issue = 'Could not verify your account. Check your connection.';
			lock();
		} finally {
			if (!signal.aborted) checking = false;
		}
	}

	onMount(() => {
		// OAuth returns to a new document without going through the switch button.
		const channel = new BroadcastChannel('motet:account');
		channel.onmessage = ({ data }) => {
			if (data === 'changed') accountChanged();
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
			changing = true;
			issue = '';
			dialog.showModal();
		};

		const end = (event: Event) => {
			changing = false;

			if (locked) return;

			if (event instanceof CustomEvent && event.detail) issue = event.detail;
			else unlock();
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
	onpageshow={(event) => {
		if (event.persisted) {
			lock();
			void check();
		}
	}}
/>
<svelte:document
	onvisibilitychange={() => {
		if (!document.hidden) void check();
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
	{#if locked && !changing}
		<p>Switch back in another tab to keep your work. Reloading discards unsaved changes.</p>
	{/if}
	{#if !changing && issue}<p role="alert">{issue}</p>{/if}
	{#if locked && !changing}
		<div>
			<button
				class="m-button m-button--variant_filled"
				type="button"
				disabled={checking}
				onclick={check}>Check again</button
			>
			<button
				class="m-button m-button--variant_text"
				type="button"
				onclick={() => location.reload()}>Reload</button
			>
		</div>
	{:else if !changing}
		<button class="m-button m-button--variant_text" type="button" onclick={unlock}>Close</button>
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
