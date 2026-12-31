import { createContext, getAbortSignal } from 'svelte';

// A route can remount its feed after Back, an account check or a change of Inbox filter.
// Only the first mount is a visit, even if it never got as far as checking memberships.
export const [activityVisit, setActivityVisit] = createContext<{ fresh: boolean }>();

// Avoid writing a player ID. This is not secret: someone who knows the DID can test it.
async function preferenceKey(actor: string) {
	const prefix = 'motet.autoActivity.v1:';
	const bytes = new TextEncoder().encode(prefix + actor);
	const digest = await crypto.subtle.digest('SHA-256', bytes);

	return prefix + btoa(String.fromCharCode(...new Uint8Array(digest)));
}

export function automaticActivity(account: () => string | undefined, hide: () => void) {
	let target: { actor: string; key: string } | undefined;
	let enabled = $state<boolean>();
	let issue = $state('');

	function unavailable() {
		enabled = undefined;
		issue = 'Couldn’t read this browser’s private activity setting. Check browser storage.';
	}

	function read() {
		if (!target || target.actor !== account()) return false;

		try {
			enabled = localStorage.getItem(target.key) === '1';
			issue = '';
		} catch {
			unavailable();
		}

		return enabled === true;
	}

	function changed(event: StorageEvent) {
		if (event.key !== null && event.key !== target?.key) return;

		// A later opt-in in another tab must not restart this visit.
		if (!read() || event.newValue !== '1') hide();
	}

	$effect(() => {
		const actor = account();

		if (!actor) return;
		const signal = getAbortSignal();
		void preferenceKey(actor).then(
			(key) => {
				if (signal.aborted || account() !== actor) return;
				target = { actor, key };
				read();
				window.addEventListener('storage', changed, { signal });
			},
			() => {
				if (!signal.aborted) unavailable();
			}
		);

		return () => {
			target = undefined;
			enabled = undefined;
			issue = '';
		};
	});

	function save(next: boolean) {
		if (!target || target.actor !== account() || document.hidden) return false;

		if (!next) hide();

		try {
			if (next) localStorage.setItem(target.key, '1');
			else localStorage.removeItem(target.key);

			if (read() === next && !issue) return true;
		} catch {
			// Keep the last confirmed state so the player can try turning it off again.
		}

		issue = next
			? 'Couldn’t confirm your choice. Check browser storage.'
			: 'Activity hidden, but automatic checks may still be on. Check browser storage.';

		return false;
	}

	return {
		read,
		save,
		get enabled() {
			return enabled;
		},
		get issue() {
			return issue;
		}
	};
}
