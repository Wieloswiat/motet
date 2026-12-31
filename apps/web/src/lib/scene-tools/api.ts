import {
	at_motet_pilot_scenetools as api,
	type at_motet_pilot_scenetooldefs as defs
} from '@motet/lexicons';
import { procedure } from '#lib/api.js';
import { rollRequest, type RollRequest } from '#lib/components/dice.js';
import { playerDid } from '#lib/components/players.js';
import { isOpaqueMemberId } from '#lib/member-play/api.js';
import { filters, type Filters } from '#lib/moderation/api.js';
import { recordObject, visibility } from '#lib/moderation/reading.js';
import { isString, nameTooLong } from '#lib/text.js';

export type Grant = defs.Grant;

export type Prompt = defs.Prompt;

export type Status = api.SceneToolsOutput;

export type Input = api.SceneToolsInput;

export type Change =
	| { action: 'assign'; target: string; card: string }
	| { action: 'ask'; target: string; roll: RollRequest }
	| { action: 'revoke' | 'cancel'; target: string }
	| { action: 'decline'; prompt: string };

type Address = Pick<Input, 'actor' | 'world' | 'scene' | 'id'>;

export function sameScene(left: Address, right: Address) {
	return (
		left.actor === right.actor &&
		left.world === right.world &&
		left.scene === right.scene &&
		left.id === right.id
	);
}

export function selection(actor: string, world?: string, scene?: string, id?: string) {
	if (!playerDid(actor)) return;

	if (id !== undefined) {
		if (world === undefined && scene === undefined && isOpaqueMemberId(id)) return { actor, id };
	} else if (world && playerDid(world) && scene) return { actor, world, scene };
}

// A public post carries the whole grant, including the original name and card CID.
// Compare against the validated status without assuming JSON field order.
export function sameGrant(candidate: unknown, current: Grant): candidate is Grant {
	if (!recordObject(candidate)) return false;
	const fields = Object.entries(candidate);

	return (
		fields.length === Object.keys(current).length &&
		fields.every(([key, value]) => Object.hasOwn(current, key) && current[key] === value)
	);
}

function tid(value?: string) {
	return isString(value) && /^[234567abcdefghij][234567a-z]{12}$/.test(value);
}

function validPlayer(did: string) {
	return isString(did) && playerDid(did);
}

function validCard(card: defs.Card, status: Status) {
	return (
		validPlayer(card.author) &&
		(!status.canAssign || card.author === status.actor) &&
		tid(card.card) &&
		isString(card.name) &&
		!!card.name.trim() &&
		!nameTooLong(card.name) &&
		(status.id
			? tid(card.revision) && card.cid === undefined
			: isString(card.cid) && !!card.cid && card.revision === undefined)
	);
}

function distinct<T>(entries: T[], key: (entry: T) => string) {
	return (
		Array.isArray(entries) &&
		entries.length <= 100 &&
		new Set(entries.map(key)).size === entries.length
	);
}

function matches(input: Input, status: Status) {
	const { actor, canAssign, canAsk, players, cards, grants, prompts } = status;

	return (
		sameScene(status, input) &&
		tid(status.revision) &&
		isString(status.sceneCid) &&
		!!status.sceneCid &&
		[true, false].includes(canAssign) &&
		[true, false].includes(canAsk) &&
		(canAssign || canAsk
			? players !== undefined && distinct(players, (did) => did) && players.every(validPlayer)
			: players === undefined) &&
		(canAssign
			? cards !== undefined &&
				distinct(cards, (entry) => entry.card) &&
				cards.every((card) => validCard(card, status))
			: cards === undefined) &&
		distinct(grants, (entry) => entry.controller) &&
		distinct(grants, (entry) => entry.grant) &&
		grants.every(
			(entry) =>
				// The whole grant can become part of a public post. Never copy extra fields.
				Object.keys(entry).length === 6 &&
				tid(entry.grant) &&
				validCard(entry, status) &&
				(canAssign ? players?.includes(entry.controller) : entry.controller === actor)
		) &&
		distinct(prompts, (entry) => entry.target) &&
		distinct(prompts, (entry) => entry.prompt) &&
		prompts.every(
			(entry) =>
				tid(entry.prompt) &&
				rollRequest(entry.roll) &&
				(canAsk ? players?.includes(entry.target) : entry.target === actor)
		)
	);
}

// Filter private names locally. They must never go to the safety service.
function visible(status: Status, safety: Filters) {
	const player = (author: string) => visibility(safety, { author, text: author }) === 'show';

	const card = ({ author, name }: defs.Card) =>
		visibility(safety, { author, text: name }) === 'show';

	return {
		...status,
		players: status.players?.filter(player),
		cards: status.cards?.filter(card),
		grants: status.grants.filter((entry) => player(entry.controller) && card(entry)),
		prompts: status.prompts.filter((entry) => player(entry.target))
	};
}

export async function sceneTools(input: Input, signal: AbortSignal, safety?: Filters) {
	const status = await procedure<Input, Status>(
		api.SceneToolsNsid,
		input,
		AbortSignal.any([signal, AbortSignal.timeout(50_000)]),
		input.actor
	);

	if (!matches(input, status)) throw new Error('Unconfirmed scene tools');

	signal.throwIfAborted();
	const checked = safety ?? (await filters({ actor: input.actor, action: 'get' }, signal));

	return { status: visible(status, checked), safety: checked };
}
