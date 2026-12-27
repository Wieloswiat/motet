// Only the navigation that replaces Home may pass a choice to the picker.
// A World ID is not a grant. The picker still checks the current membership.
type Choice = { actor: string; world: string; expires: number; cancel: () => void };

let arriving: Choice | undefined;

export function prepareWorld(actor: string, world: string) {
	if (import.meta.env.SSR) return;
	const lifetime = 15_000;
	const controller = new AbortController();
	const { signal } = controller;
	const timer = window.setTimeout(cancel, lifetime);
	let choice: Choice | undefined = { actor, world, expires: Date.now() + lifetime, cancel };

	function cancel() {
		if (arriving === choice) arriving = undefined;
		choice = undefined;
		controller.abort();
		window.clearTimeout(timer);
	}

	for (const event of [
		'motet:changing-account',
		'motet:stale-account',
		'motet:leaving-account',
		'pagehide'
	]) {
		window.addEventListener(event, cancel, { signal });
	}

	document.addEventListener('visibilitychange', cancel, { signal });

	return {
		cancel,
		arrive() {
			if (!choice) return;
			arriving?.cancel();
			arriving = choice;
		}
	};
}

// Consume on mount, before awaiting anything. Even a mismatch spends the choice.
export function consumeWorld(actor: string): string | undefined {
	const choice = arriving;
	choice?.cancel();

	if (choice && choice.actor === actor && Date.now() < choice.expires) return choice.world;
}
