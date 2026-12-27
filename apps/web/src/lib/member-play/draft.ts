import { at_motet_pilot_memberdraft as api } from '@motet/lexicons';
import { procedure } from '#lib/api.js';
import { byteLength, isString } from '#lib/text.js';
import { isOpaqueMemberId } from './api.js';

export type SavedDraft = { revision: string; body: string };

export type DraftAction =
	| { action: 'get' }
	| { action: 'save'; revision?: string; body: string }
	| { action: 'delete'; revision: string };

export async function memberDraft(
	actor: string,
	id: string,
	change: DraftAction,
	signal: AbortSignal
): Promise<SavedDraft | undefined> {
	const reply = await procedure<api.MemberDraftInput, api.MemberDraftOutput>(
		api.MemberDraftNsid,
		{ actor, id, ...change },
		AbortSignal.any([signal, AbortSignal.timeout(50_000)]),
		actor
	);

	if (reply.id !== id) throw new Error('Unconfirmed scene');
	const { revision, body } = reply;

	if (change.action !== 'save' && revision === undefined && body === undefined) return;

	if (isString(revision) && isOpaqueMemberId(revision)) {
		if (change.action === 'save' && body === undefined && revision !== change.revision)
			return { revision, body: change.body };

		if (change.action === 'get' && isString(body) && body.trim() && byteLength(body) <= 65_536)
			return { revision, body };
	}

	throw new Error('Unconfirmed draft');
}
