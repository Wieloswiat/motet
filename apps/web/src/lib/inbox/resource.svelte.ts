import { flushSync, onMount, untrack } from 'svelte';
import { XrpcError } from '#lib/api.js';
import { subscribeAccounts } from '#lib/components/accounts.js';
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

// Only the guard's verified active account can resume a hidden tab. A saved
// account in the same browser must not reopen that player's notifications.
export function activeReader(account: () => string, depart?: () => void) {
	let active = $state(false);

	onMount(() => {
		active = !document.hidden;

		const leave = onAccountLeave(() => {
			active = false;
			depart?.();
		});

		const suspend = () => flushSync(() => (active = false));

		function hide() {
			if (document.hidden) suspend();
		}

		const unsubscribe = subscribeAccounts(([current]) => {
			if (document.hidden || current?.did !== account()) suspend();
			else active = true;
		});

		document.addEventListener('visibilitychange', hide);
		window.addEventListener('motet:changing-account', suspend);
		window.addEventListener('motet:account-check-failed', suspend);

		return () => {
			document.removeEventListener('visibilitychange', hide);
			window.removeEventListener('motet:changing-account', suspend);
			window.removeEventListener('motet:account-check-failed', suspend);
			unsubscribe();
			leave();
		};
	});

	return () => active && !document.hidden;
}

export function checkInboxAccount(error: XrpcError) {
	if (error.status === 401 || error.error === 'AuthRequired') {
		window.dispatchEvent(new Event('motet:stale-account'));
	}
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
	let needsRefresh = false;

	const active = activeReader(account, () => {
		needsRefresh = true;
		clear();
	});

	let data = $state.raw<T>();
	let phase = $state<'idle' | 'saving' | 'loading'>('idle');
	let issue = $state('');
	let status = $state('');
	let pending: AbortController | undefined;

	function clear() {
		pending?.abort();

		if (phase === 'saving') needsRefresh = true;
		data = undefined;
		phase = 'idle';
		status = '';
		issue = 'Refresh to check your notifications.';
	}

	async function refresh(patch?: Change) {
		if (!active() || phase !== 'idle' || (patch && data?.actor !== account())) return;
		needsRefresh = false;
		const actor = account();
		pending = new AbortController();
		const { signal } = pending;
		phase = patch ? 'saving' : 'loading';
		issue = '';
		status = patch ? 'Saving…' : 'Loading…';

		try {
			if (patch) {
				await change(actor, signal, patch);

				if (signal.aborted || actor !== account() || !active()) return;
				phase = 'loading';
			}

			const result = await load(actor, signal);

			if (signal.aborted || actor !== account() || !active()) return;

			if (patch && 'mentions' in patch && result.mentions !== patch.mentions)
				throw new Error('Inbox mention preference not confirmed');
			data = result;
			status = patch ? 'Saved.' : '';

			const counts = result.counts;

			if (counts || patch) {
				window.dispatchEvent(new CustomEvent('motet:inbox', { detail: { actor, counts } }));
			}
		} catch (error) {
			if (signal.aborted || actor !== account() || !active()) return;

			if (error instanceof XrpcError) checkInboxAccount(error);

			if (signal.aborted) return;
			needsRefresh = true;

			if (patch || data?.counts)
				window.dispatchEvent(new CustomEvent('motet:inbox', { detail: { actor, clear: true } }));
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

		if (!active()) return;

		if (!needsRefresh) untrack(() => void refresh());

		return clear;
	});

	return {
		get active() {
			return active();
		},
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
