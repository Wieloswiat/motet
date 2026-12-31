import { goto, onNavigate } from '$app/navigation';
import { resolve } from '$app/paths';
import { onMount } from 'svelte';
import { prepareWorld, type ActivitySelection } from '#lib/member-play/handoff.js';

export function memberNavigation(actor: () => string) {
	let opening: ReturnType<typeof prepareWorld>;
	let failed = $state(false);

	function cancel() {
		opening?.cancel();
		opening = undefined;
		failed = false;
	}

	onMount(() => {
		window.addEventListener('motet:opening-member-world', cancel);

		return () => {
			window.removeEventListener('motet:opening-member-world', cancel);
			cancel();
		};
	});

	// The source page unmounts before the next page mounts. Release the choice only when
	// SvelteKit commits this navigation, not while it loads or preloads a page.
	onNavigate(({ type, to, shallow }) => {
		if (
			type === 'goto' &&
			!shallow &&
			to?.route.id === '/play/continue' &&
			!to.url.search &&
			!to.url.hash
		) {
			opening?.arrive();
			opening = undefined;
		} else cancel();
	});

	async function open(world: string, scene?: ActivitySelection) {
		if (document.hidden) return;
		// A second click can come from another shelf before the first navigation commits.
		window.dispatchEvent(new Event('motet:opening-member-world'));
		const choice = prepareWorld(actor(), world, scene);
		opening = choice;

		try {
			await goto(resolve('/play/continue'), { refreshAll: true });
		} catch {
			if (opening === choice) failed = true;
		} finally {
			choice?.cancel();

			if (opening === choice) opening = undefined;
		}
	}

	return {
		cancel,
		open,
		get failed() {
			return failed;
		}
	};
}
