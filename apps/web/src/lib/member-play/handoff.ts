export type ActivitySelection = { choice: string; cursor?: string };

// Pass a private destination only to the next mounted picker, never to the browser history.
// A World ID is not a grant. The picker still checks the current membership.
type Destination = { world: string; scene?: ActivitySelection };

type Choice = Destination & { actor: string; expires: number; cancel: () => void };

let arriving: Choice | undefined;

export function prepareWorld(actor: string, world: string, scene?: ActivitySelection) {
	if (import.meta.env.SSR) return;
	const lifetime = 15_000;
	const controller = new AbortController();
	const { signal } = controller;
	const timer = window.setTimeout(cancel, lifetime);
	let choice: Choice | undefined = { actor, world, scene, expires: Date.now() + lifetime, cancel };

	function cancel() {
		if (arriving === choice) arriving = undefined;
		choice = undefined;
		controller.abort();
		window.clearTimeout(timer);
	}

	for (const event of [
		'motet:changing-account',
		'motet:stale-account',
		'motet:account-check-failed',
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
export function consumeWorld(actor: string): Destination | undefined {
	const choice = arriving;
	choice?.cancel();

	if (choice && choice.actor === actor && Date.now() < choice.expires) {
		return { world: choice.world, scene: choice.scene };
	}
}
