import { isString } from '#lib/text.js';

export type Action =
	| { action: 'status' }
	| { action: 'request'; address: string }
	| { action: 'verify'; revision: string; code: string }
	| { action: 'remove'; revision: string };

export type Enrollment =
	| { actor: string; state: 'unavailable' | 'off' }
	| { actor: string; state: 'reset'; revision: string }
	| {
			actor: string;
			state: 'pending' | 'daily';
			revision: string;
			hint?: string;
			paused?: boolean;
	  };

const uuid = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

export async function inboxEmail(
	actor: string,
	input: Action,
	signal: AbortSignal
): Promise<Enrollment | { error: number }> {
	const response = await fetch('/oauth/inbox-email', {
		method: 'POST',
		referrerPolicy: 'origin',
		credentials: 'same-origin',
		mode: 'same-origin',
		redirect: 'error',
		cache: 'no-store',
		headers: { 'content-type': 'application/json', 'X-Motet-Account': actor },
		body: JSON.stringify(input),
		signal
	});

	if (response.status !== 200) return { error: response.status };
	const reply: Enrollment = await response.json();

	if (reply.actor !== actor) return { error: 401 };
	const { state } = reply;

	if (state === 'off' || state === 'unavailable') return { actor, state };

	if (state === 'reset' || state === 'pending' || state === 'daily') {
		const { revision } = reply;

		if (!isString(revision) || !uuid.test(revision)) throw new Error('Invalid email revision');

		if (state === 'reset') return { actor, state, revision };
		const { hint, paused } = reply;

		if (
			(hint === undefined || isString(hint)) &&
			(paused === undefined || paused === true || paused === false)
		)
			return { actor, state, revision, hint, paused };
	}

	throw new Error('Unconfirmed email status');
}
