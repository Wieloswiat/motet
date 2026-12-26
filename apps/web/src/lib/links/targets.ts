import { storedWorldDid } from '#lib/motet/world-name.js';
import { parsePlace, type Place } from '../../routes/w/[world]/play/reading.js';
import { isSceneKey } from '../../routes/w/[world]/play/records.js';

export type LinkTarget =
	| { kind: 'profile'; author: string }
	| { kind: 'character'; author: string; rkey: string; world?: string }
	| { kind: 'world'; world: string }
	| { kind: 'lore'; world: string; page?: string; version?: string; anchor?: string }
	| { kind: 'scene'; world: string; scene: string; place?: Place };

const tid = /^[234567ab][2-7a-z]{12}$/;

// The AppView indexes lore revisions by their base32 DAG-CBOR/SHA-256 record CID.
const recordCid = /^bafyrei[a-h][a-z2-7]{50}[aeimquy4]$/;

// SvelteKit reserves these suffixes even if the record key would be valid.
const frameworkEndpoint = /(?:^|\.html)__(?:data\.json|route\.js)$/;

function routeDid(value: string) {
	// Never give an escaped delimiter a second chance to change the route.
	return storedWorldDid(value) && !value.includes('%') && !frameworkEndpoint.test(value);
}

function valid(target: LinkTarget) {
	if (target.kind === 'profile') return routeDid(target.author);

	if (target.kind === 'character')
		return (
			routeDid(target.author) &&
			tid.test(target.rkey) &&
			(target.world === undefined || routeDid(target.world))
		);

	if (!routeDid(target.world)) return false;

	if (target.kind === 'world') return true;

	if (target.kind === 'lore') {
		const { page, version, anchor } = target;
		// Heading IDs use one-based line numbers in a body limited to 16 KiB.
		const line = /^section-([1-9]\d{0,4})$/.exec(anchor ?? '')?.[1];

		return (
			(page === undefined || tid.test(page)) &&
			(version === undefined || (page !== undefined && recordCid.test(version))) &&
			(anchor === undefined ||
				anchor === 'article' ||
				(line !== undefined && Number(line) <= 16384))
		);
	}

	const { scene, place } = target;

	// The static composer at /play/new wins over [scene].
	return (
		isSceneKey(scene) &&
		scene !== 'new' &&
		!frameworkEndpoint.test(scene) &&
		(place === undefined ||
			(Number.isSafeInteger(place.epoch) &&
				place.epoch >= 0 &&
				place.epoch <= 0xffff_ffff &&
				Number.isSafeInteger(place.seq) &&
				place.seq >= 0))
	);
}

/** A portable root-relative reader link, never a URL supplied by the author. */
export function targetPath(target: LinkTarget): string | null {
	if (!valid(target)) return null;

	if (target.kind === 'profile') return `/profile/${encodeURIComponent(target.author)}`;

	if (target.kind === 'character') {
		const base = target.world
			? `/w/${encodeURIComponent(target.world)}/characters`
			: '/characters/public';

		return `${base}/${encodeURIComponent(target.author)}/${target.rkey}`;
	}

	const root = `/w/${encodeURIComponent(target.world)}`;

	if (target.kind === 'world') return root;

	if (target.kind === 'scene') {
		const { scene, place } = target;
		const from = place ? `?from=${place.epoch}:${place.seq}` : '';

		return `${root}/play/${encodeURIComponent(scene)}${from}`;
	}

	const { page, version, anchor } = target;
	const query = page ? `?page=${page}` : '';
	const revision = version ? `&version=${version}` : '';

	return `${root}/lore${query}${revision}${anchor ? `#${anchor}` : ''}`;
}

function readPath(path: string): LinkTarget | null {
	const profile = /^\/profile\/([^/?#]+)$/.exec(path);

	if (profile) return { kind: 'profile', author: decodeURIComponent(profile[1]) };

	const card = /^\/(?:characters\/public|w\/([^/?#]+)\/characters)\/([^/?#]+)\/([^/?#]+)$/.exec(
		path
	);

	if (card)
		return {
			kind: 'character',
			world: card[1] && decodeURIComponent(card[1]),
			author: decodeURIComponent(card[2]),
			rkey: decodeURIComponent(card[3])
		};

	const root = /^\/w\/([^/?#]+)(\/.*)?$/.exec(path);

	if (!root) return null;
	const world = decodeURIComponent(root[1]);

	if (!root[2]) return { kind: 'world', world };

	const lore = /^\/lore(?:\?page=([^&?#]+)(?:&version=([^&?#]+))?)?(?:#([^#]+))?$/.exec(root[2]);

	if (lore)
		return {
			kind: 'lore',
			world,
			page: lore[1] && decodeURIComponent(lore[1]),
			version: lore[2] && decodeURIComponent(lore[2]),
			anchor: lore[3] && decodeURIComponent(lore[3])
		};

	const play = /^\/play\/([^/?#]+)(?:\?from=([^&?#]+))?$/.exec(root[2]);

	if (!play) return null;
	const scene = decodeURIComponent(play[1]);

	if (!play[2]) return { kind: 'scene', world, scene };
	const place = parsePlace(decodeURIComponent(play[2]));

	return place ? { kind: 'scene', world, scene, place } : null;
}

/** Accept pasted absolute links only when the caller supplies the current URL.origin. */
export function parseTarget(value: string, origin?: string): LinkTarget | null {
	if (value.length > 16384 || /[\s\p{Cc}\\]/u.test(value)) return null;
	// Keep the original path: the URL API silently collapses dot segments.
	const site = /^https?:\/\/[^/?#@%]+/i.exec(value);

	if (site && (!origin || URL.parse(site[0])?.origin !== origin)) return null;

	try {
		const target = readPath(site ? value.slice(site[0].length) : value);

		return target && valid(target) ? target : null;
	} catch (error) {
		// A malformed percent escape is ordinary text, not a broken page.
		if (error instanceof URIError) return null;
		throw error;
	}
}
