import {
	at_motet_pilot_post,
	at_motet_pilot_scene,
	type at_motet_pilot_querydefs
} from '@motet/lexicons';
import { decodeRoll, type RollResult } from '#lib/components/dice.js';
import { isString } from '#lib/text.js';
import { ownCharacter } from './[scene]/public-draft.js';

export interface SceneView {
	key: string;
	title: string;
	state: string;
	cast: string[];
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
	roll?: RollResult;
}

export function isSceneKey(key: string): boolean {
	return (
		!!key && key.length <= 512 && key !== '.' && key !== '..' && /^[A-Za-z0-9._~:-]+$/.test(key)
	);
}

export function decodeScene(
	record: at_motet_pilot_querydefs.Record,
	worldDid: string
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
