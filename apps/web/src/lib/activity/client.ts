import {
	at_motet_pilot_listactivity as api,
	type at_motet_pilot_play_listactivity as play
} from '@motet/lexicons';
import { procedure } from '#lib/api.js';
import { storedWorldDid, worldLabel } from '#lib/motet/world-name.js';
import { byteLength, isString } from '#lib/text.js';
import { isSceneKey } from '../../routes/w/[world]/play/records.js';

const kinds = [
	{ kind: 'turn', label: 'Your turn', icon: 'front_hand', needs: true },
	{ kind: 'invited', label: 'Invitation', icon: 'mail', needs: true },
	{ kind: 'revise', label: 'Changes requested', icon: 'edit', needs: true },
	{ kind: 'accepted', label: 'Application accepted', icon: 'how_to_reg', needs: false },
	{ kind: 'declined', label: 'Application declined', icon: 'gavel', needs: false },
	{ kind: 'pending', label: 'Application pending', icon: 'schedule', needs: false }
] as const;

// Match the server's idea of blank. Unlike Rust, JavaScript's trim() also removes U+FEFF.
function plain(text: string | undefined, limit: number) {
	return (
		isString(text) &&
		/\P{White_Space}/u.test(text) &&
		byteLength(text) <= limit &&
		!/\p{Cc}/u.test(text)
	);
}

function date(value: string | undefined) {
	return isString(value) && Number.isFinite(Date.parse(value));
}

const fields = new Set([
	'world',
	'worldName',
	'kind',
	'scene',
	'sceneCid',
	'title',
	'dueAt',
	'updatedAt'
]);

function entry(item: play.Item) {
	const { world, worldName, kind, scene, sceneCid, title, dueAt, updatedAt } = item;
	const status = kinds.find((candidate) => candidate.kind === kind);
	const turn = kind === 'turn';
	const application = !turn && kind !== 'invited';

	if (
		!status ||
		Object.keys(item).some((key) => !fields.has(key)) ||
		!storedWorldDid(world) ||
		(worldName !== undefined && !plain(worldName, 640)) ||
		(application ? !date(updatedAt) : updatedAt !== undefined) ||
		(turn
			? !isString(scene) ||
				!isSceneKey(scene) ||
				!plain(sceneCid, 256) ||
				!sceneCid?.trim() ||
				!plain(title, 1200) ||
				!date(dueAt)
			: [scene, sceneCid, title, dueAt].some((value) => value !== undefined))
	)
		throw new Error('Invalid activity');

	// A valid title can still show nothing. Omit only that turn, not the whole page.
	if (turn && !title?.trim()) return [];

	const name = worldLabel({ did: world, displayName: worldName });

	return [{ ...status, world, name, scene, title, dueAt, updatedAt }];
}

export async function listActivity(actor: string, signal: AbortSignal, cursor?: string) {
	const request = AbortSignal.any([signal, AbortSignal.timeout(15000)]);

	const page = await procedure<api.ListActivityInput, api.ListActivityOutput>(
		api.ListActivityNsid,
		{ cursor },
		request,
		actor
	);

	request.throwIfAborted();
	const next = page.cursor;

	if (
		page.actor !== actor ||
		!Array.isArray(page.items) ||
		page.items.length > 12 ||
		(next !== undefined &&
			(!isString(next) || !/^[A-Za-z0-9_-]{1,1024}$/.test(next) || next === cursor))
	)
		throw new Error('Unconfirmed activity page');

	return { items: page.items.flatMap(entry), cursor: next };
}
