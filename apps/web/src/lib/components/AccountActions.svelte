<script lang="ts">
	import { resolve } from '$app/paths';
	import { page } from '$app/state';
	import { onMount, type Snippet } from 'svelte';
	import { accountLabel, browserAccounts, subscribeAccounts, type Account } from './accounts.js';

	let { session, children, onadd }: { session: Account; children?: Snippet; onadd?: () => void } =
		$props();

	let accounts = $state<Account[]>();
	let busy = $state(false);
	let loadFailed = $state(false);

	// Never carry consent attempts, search terms or login URLs to another account.
	const publicPages = [
		'/search',
		'/new-world',
		'/settings',
		'/characters',
		'/characters/public/[author]/[rkey]',
		'/w/[world]',
		'/w/[world]/members',
		'/w/[world]/play',
		'/w/[world]/play/new',
		'/w/[world]/play/[scene]'
	];

	let returnTo = $derived(
		page.status === 200 &&
			publicPages.includes(page.route.id ?? '') &&
			/^\/(?!\/)(?:[\w./:~-]|%3a)+$/i.test(page.url.pathname)
			? page.url.pathname
			: '/'
	);

	let identity = $derived(
		session.handle === 'handle.invalid' ? 'this account' : `@${session.handle}`
	);

	let signOutLabel = $derived(accounts?.length === 1 ? 'Sign out' : `Sign out of ${identity}`);

	onMount(() => {
		const request = new AbortController();
		void browserAccounts(request.signal)
			.then((list) => {
				if (request.signal.aborted) return;

				if (list[0]?.did !== session.did) {
					window.dispatchEvent(new Event('motet:stale-account'));

					return;
				}

				accounts = list;
			})
			.catch(() => {
				if (!request.signal.aborted) loadFailed = true;
			});

		const unsubscribe = subscribeAccounts((list) => {
			if (list[0]?.did !== session.did) return;
			request.abort();
			accounts = list;
			loadFailed = false;
		});

		return () => {
			unsubscribe();
			request.abort();
		};
	});

	async function change(action: 'switch' | 'sign-out' | 'sign-out-all', target?: Account) {
		if (busy) return;

		// Navigation guards alone run too late: the session will already have changed.
		if (!window.dispatchEvent(new Event('motet:before-sign-out', { cancelable: true }))) return;
		busy = true;
		window.dispatchEvent(new Event('motet:changing-account'));
		let issue = '';

		try {
			const response = await fetch(`/oauth/${action}`, {
				method: 'POST',
				redirect: 'error',
				headers: { 'X-Motet-Account': session.did },
				body: target && new URLSearchParams({ did: target.did }),
				signal: AbortSignal.timeout(30000)
			});

			if (response.status === 409 || response.status === 401) {
				window.dispatchEvent(new Event('motet:stale-account'));

				return;
			}

			// A failed upstream revocation can still remove the local session.
			const uncertain = response.status === 502 && action !== 'switch';

			if (response.status !== 204 && !uncertain) throw new Error('Account request failed.');

			const signedOut =
				action === 'sign-out-all' || (action === 'sign-out' && accounts?.length === 1);

			window.dispatchEvent(new Event('motet:leaving-account'));

			if (uncertain) location.replace(resolve('/settings?revocation=failed'));
			else location.replace(signedOut ? resolve('/sign-in') : resolve('/'));
		} catch {
			issue =
				action === 'switch'
					? 'Could not switch accounts. Please try again.'
					: 'Could not sign out. Please try again.';
		} finally {
			busy = false;
			window.dispatchEvent(new CustomEvent('motet:account-change-ended', { detail: issue }));
		}
	}
</script>

<div class="accounts" aria-busy={busy}>
	<div class="current">
		<span class="m-avatar m-avatar--kind_account m-avatar--size_sm" aria-hidden="true"
			>{accountLabel(session)[0]?.toUpperCase()}</span
		>
		<strong>{accountLabel(session)}</strong>
		<span class="m-icon" aria-label="Current account" role="img">check</span>
	</div>
	{#if accounts}
		{#each accounts.slice(1) as account (account.did)}
			<button
				class="m-page__navItem"
				type="button"
				disabled={busy}
				aria-label={`Switch to ${accountLabel(account)}`}
				onclick={() => change('switch', account)}
			>
				<span class="m-avatar m-avatar--kind_account m-avatar--size_sm" aria-hidden="true"
					>{accountLabel(account)[0]?.toUpperCase()}</span
				>
				<span>{accountLabel(account)}</span>
			</button>
		{/each}
		{#if accounts.length < 5}
			<a
				class="m-page__navItem"
				href={resolve(`/sign-in?add=true&returnTo=${encodeURIComponent(returnTo)}`)}
				onclick={onadd}
			>
				<span class="m-icon" aria-hidden="true">person_add</span> Add account
			</a>
		{:else}
			<p>Sign out of one account to add another.</p>
		{/if}
	{:else if loadFailed}
		<p role="status">Could not check other accounts.</p>
	{:else}
		<p role="status">Checking accounts…</p>
	{/if}
</div>

{@render children?.()}

<div class="logout">
	<button type="button" class="m-page__navItem" onclick={() => change('sign-out')} disabled={busy}>
		<span class="m-icon" aria-hidden="true">logout</span>
		{signOutLabel}
	</button>
	{#if loadFailed || (accounts && accounts.length > 1)}
		<button
			type="button"
			class="m-page__navItem"
			onclick={() => change('sign-out-all')}
			disabled={busy}
		>
			<span class="m-icon" aria-hidden="true">devices_off</span> Sign out all accounts in this browser
		</button>
	{/if}
</div>

<style>
	.accounts,
	.logout {
		overflow-wrap: anywhere;
	}
	.current {
		display: flex;
		align-items: center;
		gap: 12px;
		padding: 8px 10px;
	}
	.current .m-icon {
		margin-inline-start: auto;
		color: var(--accent);
	}
	p {
		margin: 8px 10px;
		color: var(--ink-muted);
	}
	.logout {
		padding-top: 6px;
		margin-top: 6px;
		border-top: 1px solid var(--line);
	}
</style>
