import {
	at_motet_pilot_post,
	at_motet_pilot_scene,
	type at_motet_pilot_querydefs
} from '@motet/lexicons';
import { decodeRoll, type RollResult } from '#lib/components/dice.js';
import type { Filters } from '#lib/moderation/api.js';
import { recordObject, visibility } from '#lib/moderation/reading.js';
import { isString, nameTooLong } from '#lib/text.js';
import { ownCharacter } from './[scene]/public-draft.js';

export interface CastCharacter {
	author: string;
	uri: string;
	name?: string;
	// The directory supplies a sheet. The scene itself only supplies a name.
	safetyText?: string;
}

export function visibleCharacter(
	{ author, name, safetyText }: Pick<CastCharacter, 'author' | 'name' | 'safetyText'>,
	actor: string | undefined,
	filters: Filters | undefined
) {
	return (
		actor === undefined ||
		author === actor ||
		visibility(filters, { author, text: safetyText ?? name ?? '' }) === 'show'
	);
}

export function characterLabel({ name, uri }: CastCharacter): string {
	return name || `Unavailable character · ${uri.split('/').at(-1)}`;
}

export interface SceneView {
	key: string;
	title: string;
	state: string;
	cast: string[];
	characters?: CastCharacter[];
	openedBy: string;
	turnDays?: 3 | 7 | 14;
	location?: string;
	arc?: string;
}

export interface PostView {
	body: string;
	register: string;
	createdAt: string;
	characterKey?: string;
	npc?: { author: string; name: string };
	answeredRoll?: true;
	roll?: RollResult;
}

export function isSceneKey(key: string): boolean {
	return (
		!!key && key.length <= 512 && key !== '.' && key !== '..' && /^[A-Za-z0-9._~:-]+$/.test(key)
	);
}

export function decodeScene(
	record: at_motet_pilot_querydefs.Record,
	worldDid: string,
	cards?: { uri: string; name: string }[]
): SceneView | null {
	const prefix = `at://${worldDid}/${at_motet_pilot_scene.SceneNsid}/`;

	if (!record.uri.startsWith(prefix)) return null;
	const key = record.uri.slice(prefix.length);

	if (!isSceneKey(key)) return null;
	const value = record.value;

	/* oxlint-disable anti-slop/no-runtime-typeof */
	if (
		typeof value !== 'object' ||
		value === null ||
		Array.isArray(value) ||
		!('$type' in value) ||
		value.$type !== at_motet_pilot_scene.SceneNsid ||
		!('title' in value) ||
		!isString(value.title) ||
		!('state' in value) ||
		!isString(value.state) ||
		!('openedBy' in value) ||
		!isString(value.openedBy) ||
		!('cast' in value) ||
		!Array.isArray(value.cast) ||
		!value.cast.every(isString)
	)
		return null;
	/* oxlint-enable anti-slop/no-runtime-typeof */

	const scene: SceneView = {
		key,
		title: value.title,
		state: value.state,
		cast: value.cast,
		openedBy: value.openedBy
	};

	// The signed cast, not the current card list, determines who can speak.
	if ('characters' in value) {
		const uris = value.characters;

		if (!Array.isArray(uris) || uris.length > 100 || new Set(uris).size !== uris.length)
			return null;
		const names = new Map(cards?.map(({ uri, name }) => [uri, name]));
		scene.characters = [];

		for (const uri of uris) {
			if (!isString(uri)) return null;
			const author = uri.split('/')[2];

			if (!author?.startsWith('did:') || !scene.cast.includes(author) || !ownCharacter(author, uri))
				return null;
			scene.characters.push({ author, uri, name: names.get(uri) });
		}
	}

	if (
		'turnDays' in value &&
		(value.turnDays === 3 || value.turnDays === 7 || value.turnDays === 14)
	)
		scene.turnDays = value.turnDays;

	// A bad or missing assignment must not make an older scene unreadable.
	if ('location' in value && isString(value.location) && isSceneKey(value.location))
		scene.location = value.location;

	if ('arc' in value && isString(value.arc) && isSceneKey(value.arc)) scene.arc = value.arc;

	return scene;
}

export function decodePost(post: at_motet_pilot_querydefs.AdmittedPost): PostView | null {
	const value = post.value;

	/* oxlint-disable anti-slop/no-runtime-typeof */
	if (
		typeof value !== 'object' ||
		value === null ||
		Array.isArray(value) ||
		!('$type' in value) ||
		value.$type !== at_motet_pilot_post.PostNsid ||
		!('body' in value) ||
		!isString(value.body) ||
		!('register' in value) ||
		!isString(value.register) ||
		!('createdAt' in value) ||
		!isString(value.createdAt)
	)
		return null;

	/* oxlint-enable anti-slop/no-runtime-typeof */
	const content: PostView = {
		body: value.body,
		register: value.register,
		createdAt: value.createdAt
	};

	// Only the admission can supply a result. Ignore any claim inside value.
	if (post.roll) content.roll = decodeRoll(post.roll) ?? undefined;

	if (content.roll && post.answeredRoll === true) content.answeredRoll = true;

	// The card owner is needed for blocks, never as the author of the post.
	if (
		value.register === 'in-character' &&
		!('character' in value || 'memberCharacter' in value) &&
		isString(post.npcName) &&
		post.npcName.trim() &&
		!nameTooLong(post.npcName) &&
		!/\p{Cc}/u.test(post.npcName) &&
		'npc' in value &&
		recordObject(value.npc) &&
		'author' in value.npc &&
		isString(value.npc.author) &&
		'controller' in value.npc &&
		value.npc.controller === post.author &&
		'name' in value.npc &&
		value.npc.name === post.npcName
	) {
		content.npc = { author: value.npc.author, name: post.npcName };
	}

	if (
		value.register === 'in-character' &&
		'character' in value &&
		isString(value.character) &&
		ownCharacter(post.author, value.character)
	) {
		content.characterKey = value.character.split('/').at(-1);
	}

	return content;
}
