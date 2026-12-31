import { at_motet_pilot_playernotes as api } from '@motet/lexicons';
import { procedure } from '#lib/api.js';
import { isOpaqueMemberId } from '#lib/member-play/api.js';
import { byteLength, isString } from '#lib/text.js';

export const limit = 65_536;
const initial = '00000000-0000-0000-0000-000000000000';

export type Copy = { revision: string; body?: string };

export type Change =
	| { action: 'get' }
	| { action: 'save'; revision: string; membersOnly: boolean; body: string }
	| { action: 'delete'; revision: string };

export async function notebook(
	actor: string,
	world: string,
	change: Change,
	signal: AbortSignal
): Promise<Copy> {
	const reply = await procedure<api.PlayerNotesInput, api.PlayerNotesOutput>(
		api.PlayerNotesNsid,
		{ actor, world, ...change },
		AbortSignal.any([signal, AbortSignal.timeout(30_000)]),
		actor
	);

	const { revision, body } = reply;

	if (
		reply.actor !== actor ||
		reply.world !== world ||
		reply.action !== change.action ||
		!isString(revision) ||
		!isOpaqueMemberId(revision)
	)
		throw new Error('Unconfirmed notebook');

	if (change.action === 'get') {
		if (
			body === undefined ||
			(revision !== initial && isString(body) && body.trim() && byteLength(body) <= limit)
		)
			return { revision, body };
	} else if (body === undefined && revision !== initial && revision !== change.revision) {
		return { revision, body: change.action === 'save' ? change.body : undefined };
	}

	throw new Error('Unconfirmed notes');
}
