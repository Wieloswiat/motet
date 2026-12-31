import { at_motet_pilot_memberactivity as api } from '@motet/lexicons';
import { procedure } from '#lib/api.js';
import type { ActivitySelection } from '#lib/member-play/handoff.js';
import { checkDirectoryPage, selectedScene } from '#lib/member-play/table.js';
import { isString } from '#lib/text.js';

async function request(input: api.MemberActivityInput, signal: AbortSignal) {
	const timeout = AbortSignal.any([signal, AbortSignal.timeout(20_000)]);

	const result = await procedure<api.MemberActivityInput, api.MemberActivityOutput>(
		api.MemberActivityNsid,
		input,
		timeout,
		input.actor
	);

	timeout.throwIfAborted();

	if (result.actor !== input.actor || result.world !== input.world)
		throw new Error('Unconfirmed member activity');

	return result;
}

export async function listMemberActivity(
	actor: string,
	world: string,
	signal: AbortSignal,
	cursor?: string
) {
	const {
		entries,
		cursor: next,
		pending
	} = await request({ actor, world, action: 'list', cursor }, signal);

	checkDirectoryPage(entries, cursor, next, 12);

	if (
		pending !== undefined ||
		entries.some(
			({ yourTurn, dueAt, unread }) =>
				![true, false].includes(unread) ||
				![true, false].includes(yourTurn) ||
				(yourTurn ? !isString(dueAt) || !Number.isFinite(Date.parse(dueAt)) : dueAt !== undefined)
		)
	)
		throw new Error('Unconfirmed scene activity');

	return { entries, cursor, next };
}

export async function selectMemberActivity(
	actor: string,
	world: string,
	{ choice, cursor }: ActivitySelection,
	signal: AbortSignal
) {
	const result = await request({ actor, world, action: 'select', cursor, choice }, signal);

	if (result.entries !== undefined || result.cursor !== undefined)
		throw new Error('Unexpected member activity');

	return selectedScene(result.pending);
}
