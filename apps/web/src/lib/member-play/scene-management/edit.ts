import { at_motet_pilot_membersceneedit as api } from '@motet/lexicons';
import { procedure } from '#lib/api.js';
import { playerDid } from '#lib/components/players.js';
import { isString } from '#lib/text.js';
import { nextTid } from '#lib/tid.js';
import { validRole, type CastChoice, type MemberRole } from '../characters.js';
import { hostedWorld } from '../table.js';

export type Scene = api.MemberSceneEditOutput;

export type Change = 'set' | 'close' | 'reopen';

export type Request = api.MemberSceneEditInput;

export type Draft = {
	base: Scene;
	cast: string[];
	retained: MemberRole[];
	added: CastChoice[];
};

export function original(base: Scene): Draft {
	return { base, cast: base.cast, retained: base.memberRoles, added: [] };
}

export function changed({ base, cast, retained, added }: Draft) {
	return (
		added.length > 0 ||
		retained.length !== base.memberRoles.length ||
		cast.length !== base.cast.length ||
		cast.some((player, index) => player !== base.cast[index])
	);
}

export function changeRequest(action: Change, draft: Draft): Request {
	const { actor, id, sceneCid } = draft.base;
	const request = { actor, id, action, op: nextTid(), swapRecord: sceneCid };

	if (action !== 'set') return request;

	return {
		...request,
		cast: draft.cast,
		retainedRoles: draft.retained.map(({ id }) => id),
		memberCharacters: draft.added.map(({ id, revision }) => ({ id, revision }))
	};
}

export async function sceneEdit(input: Request, signal: AbortSignal, previous?: Scene) {
	const reply = await procedure<Request, Scene>(
		api.MemberSceneEditNsid,
		input,
		AbortSignal.any([signal, AbortSignal.timeout(50_000)]),
		input.actor
	);

	// Acknowledgement is by operation ID. A retry can return a later scene version.
	const { cast, memberRoles, world, turnDays, opener } = reply;

	if (
		reply.actor !== input.actor ||
		reply.id !== input.id ||
		reply.op !== input.op ||
		!hostedWorld(world) ||
		(previous && (world !== previous.world || opener !== previous.opener)) ||
		!isString(reply.sceneCid) ||
		!reply.sceneCid ||
		reply.sceneCid.length > 512 ||
		![true, false].includes(reply.archived) ||
		![true, false].includes(reply.closed) ||
		(turnDays !== undefined && ![3, 7, 14].includes(turnDays)) ||
		!Array.isArray(cast) ||
		cast.length > 100 ||
		!cast.includes(opener) ||
		!cast.every((did) => isString(did) && playerDid(did)) ||
		new Set(cast).size !== cast.length ||
		!Array.isArray(memberRoles) ||
		memberRoles.length > 100 ||
		!memberRoles.every((role) => validRole(role) && cast.includes(role.author)) ||
		new Set(memberRoles.map(({ id }) => id)).size !== memberRoles.length
	)
		throw new Error('Unconfirmed scene');

	return reply;
}
