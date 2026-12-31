import {
	at_motet_pilot_admission as admission,
	at_motet_pilot_getscene as scenes,
	type at_motet_pilot_querydefs as defs
} from '@motet/lexicons';
import { query } from '#lib/api.js';
import { filters } from '#lib/moderation/api.js';
import { recordObject } from '#lib/moderation/reading.js';
import { sameGrant, sceneTools } from '#lib/scene-tools/api.js';
import { isString } from '#lib/text.js';
import { cursorBefore } from '../reading.js';
import { decodeScene, isSceneKey } from '../records.js';
import { sceneControls } from '../scene-controls.js';
import { ownCharacter, validReply } from './public-draft.js';

export interface Source {
	actor: string;
	revision: string;
	world: string;
	scene: string;
	post: defs.AdmittedPost;
}

export function pin({ uri, cid }: defs.StrongRef): defs.StrongRef {
	return { uri, cid };
}

export function samePin(left: defs.StrongRef, right: defs.StrongRef) {
	return left.uri === right.uri && left.cid === right.cid;
}

export function validAdmission(ref: defs.StrongRef, world: string) {
	const prefix = `at://${world}/${admission.AdmissionNsid}/`;

	return (
		isString(ref?.uri) &&
		ref.uri.startsWith(prefix) &&
		isSceneKey(ref.uri.slice(prefix.length)) &&
		isString(ref.cid) &&
		/^[a-zA-Z0-9_-]{1,256}$/.test(ref.cid)
	);
}

// Older public posts may not have a predecessor field. A malformed pin is not an omission.
export function predecessor({ value }: defs.AdmittedPost, world: string) {
	if (!recordObject(value) || !('previousAdmission' in value)) return undefined;

	const prior = value.previousAdmission;

	if (!recordObject(prior) || !('uri' in prior) || !('cid' in prior)) return null;
	const { uri, cid } = prior;

	if (!isString(uri) || !isString(cid)) return null;
	const candidate = { uri, cid };

	return validAdmission(candidate, world) ? candidate : null;
}

export function inScene(post: defs.AdmittedPost, world: string, scene: string) {
	const { admission, author, uri, cid, place, value } = post;

	return (
		validAdmission(admission, world) &&
		predecessor(post, world) !== null &&
		Number.isSafeInteger(place?.epoch) &&
		place.epoch >= 0 &&
		Number.isSafeInteger(place.seq) &&
		place.seq >= 0 &&
		validReply({ uri, cid }) &&
		uri.split('/')[2] === author &&
		recordObject(value) &&
		!('memberCharacter' in value) &&
		'world' in value &&
		value.world === world &&
		'scene' in value &&
		value.scene === scene
	);
}

// The server filters raw prose. Check that the local rules for formatted text still apply.
export async function sameReader({ actor, revision }: Source, signal: AbortSignal) {
	const safety = await filters({ actor, action: 'get' }, signal);

	return !signal.aborted && safety.revision === revision;
}

// A fresh grant alone cannot reopen a draft. The same bytes can return in a later admission.
export async function canResume(source: Source, signal: AbortSignal) {
	const { actor, world, scene, post } = source;

	const [controls, page] = await Promise.all([
		sceneControls(actor, world, signal),
		query<scenes.GetSceneOutput>(
			(input, init) => fetch(input, { ...init, signal }),
			scenes.GetSceneNsid,
			{
				actor: world,
				scene,
				cursor: cursorBefore(post.place),
				limit: 1
			}
		)
	]);

	const current = page.posts[0];
	const view = decodeScene(page.scene, world, page.characters);

	if (
		controls.exactPublicEdits !== true ||
		page.world.did !== world ||
		page.world.config?.archived ||
		view?.key !== scene ||
		view.state !== 'open' ||
		!view.cast.includes(actor) ||
		!current ||
		!inScene(current, world, scene) ||
		current.author !== actor ||
		!samePin(current, post) ||
		!samePin(current.admission, post.admission) ||
		current.place.epoch !== post.place.epoch ||
		current.place.seq !== post.place.seq
	)
		return false;

	const roles = view.characters?.filter(({ author }) => actor === author);
	const value = current.value;

	if (!recordObject(value) || !('register' in value)) return false;

	// A borrowed role replaces regular assignments, even mandatory ones. A
	// historical byline alone cannot authorize another use after revocation.
	if ('npc' in value) {
		if (value.register !== 'in-character' || 'character' in value || !current.npcName) return false;
		const { status, safety } = await sceneTools({ actor, world, scene, action: 'status' }, signal);
		const grant = status.grants.find((entry) => entry.controller === actor);

		return (
			!signal.aborted &&
			status.sceneCid === page.scene.cid &&
			safety.revision === source.revision &&
			!!grant &&
			grant.name === current.npcName &&
			sameGrant(value.npc, grant)
		);
	}

	if (!(await sameReader(source, signal))) return false;

	if (value.register === 'out-of-character') return !('character' in value);
	const speaker = 'character' in value ? value.character : undefined;

	return (
		value.register === 'in-character' &&
		(speaker === undefined ||
			(isString(speaker) && ownCharacter(actor, speaker) && !!current.characterName)) &&
		(!roles?.length || roles.some(({ uri, name }) => uri === speaker && name))
	);
}
