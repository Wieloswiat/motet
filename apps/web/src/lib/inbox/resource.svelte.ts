import { untrack } from 'svelte';
import { change, type Change, type Inbox, type Settings } from './client.js';

export function onAccountLeave(clear: () => void) {
	const events = ['motet:leaving-account', 'motet:stale-account', 'pagehide'];

	for (const event of events) window.addEventListener(event, clear);

	return () => {
		clear();

		for (const event of events) window.removeEventListener(event, clear);
	};
}

// A fresh read confirms every edit, including filters, counts and inherited levels.
export function resource<T extends Inbox | Settings>(
	account: () => string,
	load: (actor: string, signal: AbortSignal) => Promise<T>
) {
	let data = $state.raw<T>();
	let busy = $state(false);
	let issue = $state('');
	let status = $state('');
	let pending: AbortController | undefined;

	function clear() {
		pending?.abort();
		data = undefined;
		busy = false;
		status = '';
		issue = 'Reload to check your account.';
	}

	async function refresh(patch?: Change) {
		if (busy || (patch && data?.actor !== account())) return;
		const actor = account();
		pending = new AbortController();
		const { signal } = pending;
		busy = true;
		issue = '';
		status = patch ? 'Saving…' : 'Loading…';

		try {
			if (patch) await change(actor, signal, patch);
			const result = await load(actor, signal);

			if (signal.aborted) return;
			data = result;
			status = patch ? 'Saved.' : '';

			const counts = result.counts;

			if (counts || patch) {
				window.dispatchEvent(new CustomEvent('motet:inbox', { detail: { actor, counts } }));
			}
		} catch {
			if (signal.aborted) return;
			data = undefined;
			status = '';
			issue = patch
				? 'Could not confirm your change. Refresh to check before trying again.'
				: 'Could not load notifications. Check your account and refresh.';
		} finally {
			if (!signal.aborted) busy = false;
		}
	}

	$effect(() => {
		account();
		untrack(() => void refresh());

		return onAccountLeave(clear);
	});

	return {
		get data() {
			return data?.actor === account() ? data : undefined;
		},
		get busy() {
			return busy;
		},
		get issue() {
			return issue;
		},
		get status() {
			return status;
		},
		refresh
	};
}
