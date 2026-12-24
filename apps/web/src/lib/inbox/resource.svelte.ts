import { untrack } from 'svelte';
import { safetyUpdates } from '#lib/moderation/reading.js';
import { change, type Change, type Inbox, type Settings } from './client.js';

export function onAccountLeave(clear: () => void) {
	const events = ['motet:leaving-account', 'motet:stale-account', 'pagehide'];

	for (const event of events) window.addEventListener(event, clear);

	return () => {
		clear();

		for (const event of events) window.removeEventListener(event, clear);
	};
}

export function onSafetyChange(recheck: () => void) {
	const updates = safetyUpdates();
	window.addEventListener('motet:safety-changed', recheck);
	updates.addEventListener('message', recheck);

	return () => {
		window.removeEventListener('motet:safety-changed', recheck);
		updates.removeEventListener('message', recheck);
	};
}

// A fresh read confirms every edit, including filters, counts and inherited levels.
export function resource<T extends Inbox | Settings>(
	account: () => string,
	load: (actor: string, signal: AbortSignal) => Promise<T>
) {
	let data = $state.raw<T>();
	let phase = $state<'idle' | 'saving' | 'loading'>('idle');
	let issue = $state('');
	let status = $state('');
	let pending: AbortController | undefined;

	function clear() {
		pending?.abort();
		data = undefined;
		phase = 'idle';
		status = '';
		issue = 'Reload to check your account.';
	}

	async function refresh(patch?: Change) {
		if (phase !== 'idle' || (patch && data?.actor !== account())) return;
		const actor = account();
		pending = new AbortController();
		const { signal } = pending;
		phase = patch ? 'saving' : 'loading';
		issue = '';
		status = patch ? 'Saving…' : 'Loading…';

		try {
			if (patch) {
				await change(actor, signal, patch);

				if (signal.aborted) return;
				phase = 'loading';
			}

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
			if (!signal.aborted) phase = 'idle';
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
			return phase !== 'idle';
		},
		get issue() {
			return issue;
		},
		get status() {
			return status;
		},
		invalidate() {
			data = undefined;

			// An in-flight edit already reads back on success. Never retry a write
			// or clear an account warning in response to a safety broadcast.
			if (issue || phase === 'saving') return;
			pending?.abort();
			phase = 'idle';
			void refresh();
		},
		refresh
	};
}
