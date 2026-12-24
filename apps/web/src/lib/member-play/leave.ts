import { beforeNavigate } from '$app/navigation';
import { onMount } from 'svelte';

// Ask before the account changes, not after revoking the session. A failed
// switch must leave the guard armed; a successful one must not ask twice.
export function guardProse(unsaved: () => boolean): () => boolean {
	let leaving = false;

	function confirmLeave(): boolean {
		return leaving || !unsaved() || window.confirm('Leave without saving your latest changes?');
	}

	beforeNavigate(({ cancel, willUnload }) => {
		if (!willUnload && !confirmLeave()) cancel();
	});
	onMount(() => {
		const controller = new AbortController();
		const { signal } = controller;
		window.addEventListener(
			'motet:before-sign-out',
			(event) => {
				if (!confirmLeave()) event.preventDefault();
			},
			{ signal }
		);
		window.addEventListener(
			'motet:leaving-account',
			() => {
				leaving = true;
			},
			{ signal }
		);
		window.addEventListener(
			'beforeunload',
			(event) => {
				if (leaving || !unsaved()) return;
				event.preventDefault();
				event.returnValue = '';
			},
			{ signal }
		);

		return () => controller.abort();
	});

	return confirmLeave;
}

export function composerKeydown(event: KeyboardEvent): void {
	if (
		event.isComposing ||
		event.repeat ||
		event.key !== 'Enter' ||
		!(event.metaKey || event.ctrlKey)
	)
		return;

	if (event.currentTarget instanceof HTMLTextAreaElement) {
		event.preventDefault();
		event.currentTarget.form?.requestSubmit();
	}
}
