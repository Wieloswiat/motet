<script module lang="ts">
	// AppView adds one of these reasons to the return address of an unfinished renewal.
	const outcomes = new Map([
		['cancelled', 'Permissions weren’t updated. You can try again.'],
		['failed', 'Your account provider couldn’t update permissions. Try again.'],
		['changed', 'Your sign-in changed before permissions were updated. Try again.'],
		['duplicate', 'This account is already signed in. Try again.']
	]);
</script>

<script lang="ts">
	import { beforeNavigate } from '$app/navigation';
	import { onMount } from 'svelte';
	import { followMemberConsent } from '#lib/member-play/api.js';

	let { actor, disabled = false }: { actor: string; disabled?: boolean } = $props();
	let pending = $state.raw<AbortController>();
	let issue = $state('');

	function abandon(): void {
		pending?.abort();
		pending = undefined;
	}

	beforeNavigate(abandon);

	onMount(() => {
		issue = outcomes.get(new URL(location.href).searchParams.get('renewal') ?? '') ?? '';
		const events = ['motet:changing-account', 'motet:stale-account', 'motet:leaving-account'];

		for (const event of events) window.addEventListener(event, abandon);

		return () => {
			for (const event of events) window.removeEventListener(event, abandon);
			abandon();
		};
	});

	async function renew(): Promise<void> {
		if (pending || disabled) return;

		if (!window.dispatchEvent(new Event('motet:before-sign-out', { cancelable: true }))) return;
		issue = '';
		pending = new AbortController();
		const { signal } = pending;
		const account = actor;

		try {
			// Never forward a consent attempt, invitation or pending change through login.
			const response = await fetch('/oauth/sign-in', {
				method: 'POST',
				mode: 'same-origin',
				redirect: 'error',
				signal,
				headers: { 'X-Motet-Account': account },
				body: new URLSearchParams({
					identifier: account,
					renew: 'true',
					returnTo: location.pathname
				})
			});

			if (signal.aborted || actor !== account) return;

			if (response.status === 409 || response.status === 401) {
				issue = 'Your sign-in changed. Reload this page before trying again.';

				return;
			}

			if (!response.ok) throw new Error('Permission request failed');
			const result: { authorizeUrl?: string } = await response.json();

			if (signal.aborted || disabled || actor !== account) return;

			if (!followMemberConsent(result.authorizeUrl)) throw new Error('Missing approval URL');
		} catch {
			if (!signal.aborted && actor === account)
				issue = 'Could not open your account provider. Try again.';
		} finally {
			if (!signal.aborted) pending = undefined;
		}
	}
</script>

<svelte:window onpagehide={abandon} />

<button
	class="m-button m-button--variant_filled"
	type="button"
	disabled={disabled || !!pending}
	onclick={renew}>{pending ? 'Opening…' : 'Update permissions'}</button
>
{#if issue}<p role="alert">{issue}</p>{/if}
