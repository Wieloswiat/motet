import { beforeNavigate } from '$app/navigation';
import { onMount } from 'svelte';

// A switch can replace the account before SvelteKit starts navigating.
export function guardOwnerKey(atRisk: () => boolean, warning: string): void {
	beforeNavigate(({ cancel, willUnload }) => {
		if (!willUnload && atRisk() && !window.confirm(warning)) cancel();
	});

	onMount(() => {
		const controller = new AbortController();
		const { signal } = controller;

		window.addEventListener(
			'motet:before-sign-out',
			(event) => {
				if (atRisk()) {
					event.preventDefault();
					window.alert('Save the World backup or leave setup before changing accounts.');
				}
			},
			{ signal }
		);
		window.addEventListener(
			'beforeunload',
			(event) => {
				if (!atRisk()) return;

				event.preventDefault();
				event.returnValue = '';
			},
			{ signal }
		);

		return () => controller.abort();
	});
}
