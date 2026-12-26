import fc from 'fast-check';
import { CID } from 'multiformats/cid';
import { create } from 'multiformats/hashes/digest';
import { expect, it } from 'vitest';
import { parseTarget, targetPath, type LinkTarget } from './targets.js';

const origin = 'https://motet.test';
const world = 'did:web:harbour.test';
const author = 'did:plc:aaaaaaaaaaaaaaaaaaaaaaaa';
const rkey = '3mbw7n5hz2222';
const root = `/w/${encodeURIComponent(world)}`;
const player = encodeURIComponent(author);

// A World-scoped link must keep both DIDs. Dropping one could open a different card or an editor.
it('preserves the reader destination across hosts and normalizes pasted DID escapes', () => {
	const links: [LinkTarget, string][] = [
		[{ kind: 'profile', author }, `/profile/${player}`],
		[{ kind: 'character', author, rkey }, `/characters/public/${player}/${rkey}`],
		[{ kind: 'character', world, author, rkey }, `${root}/characters/${player}/${rkey}`],
		[{ kind: 'world', world }, root],
		[{ kind: 'lore', world }, `${root}/lore`],
		[{ kind: 'lore', world, page: rkey, anchor: 'article' }, `${root}/lore?page=${rkey}#article`],
		[{ kind: 'scene', world, scene: 'Pier:3' }, `${root}/play/Pier%3A3`],
		[
			{ kind: 'scene', world, scene: 'pier', place: { epoch: 0, seq: 0 } },
			`${root}/play/pier?from=0:0`
		]
	];

	for (const [target, path] of links) {
		expect(targetPath(target)).toBe(path);
		expect(parseTarget(path)).toEqual(target);

		for (const site of [origin, 'http://localhost:4174']) {
			expect(parseTarget(site + decodeURIComponent(path), site)).toEqual(target);
		}
	}
});

// Losing a query or a fragment can move the reader to a newer revision or another post.
it('retains the exact version, heading and post through a browser URL round trip', () => {
	const settings: Pick<fc.Parameters, 'seed' | 'path'> = {};

	if (process.env.FC_SEED !== undefined) settings.seed = Number(process.env.FC_SEED);

	if (process.env.FC_PATH !== undefined) settings.path = process.env.FC_PATH;
	const epoch = fc.integer({ min: 0, max: 0xffff_ffff });
	const seq = fc.integer({ min: 0, max: Number.MAX_SAFE_INTEGER });
	const hash = fc.uint8Array({ minLength: 32, maxLength: 32 });
	const section = fc.integer({ min: 1, max: 16384 });

	fc.assert(
		fc.property(hash, section, fc.record({ epoch, seq }), (bytes, line, place) => {
			const version = CID.createV1(0x71, create(0x12, bytes)).toString();
			const anchor = `section-${line}`;
			const scene = { kind: 'scene', world, scene: 'pier', place } as const;
			const lore = { kind: 'lore', world, page: rkey, version, anchor } as const;
			const history = new URL(`${root}/lore?page=${rkey}&version=${version}#${anchor}`, origin);
			const post = new URL(`${root}/play/pier`, origin);
			post.searchParams.set('from', `${place.epoch}:${place.seq}`);

			expect(parseTarget(history.href, origin)).toEqual(lore);
			expect(targetPath(lore)).toBe(history.href.slice(origin.length));
			expect(parseTarget(post.href, origin)).toEqual(scene);
			expect(targetPath(scene)).toBe(`${root}/play/pier?from=${place.epoch}:${place.seq}`);
		}),
		settings
	);
});

// Parsing the URL first can erase traversal, empty credentials and invalid whitespace.
it('does not turn disguised or off-site URLs into trusted local links', () => {
	for (const prefix of [
		'https://other.test',
		'//motet.test',
		`${origin}.example`,
		`${origin}:444`,
		'http://motet.test',
		'https://me:pw@motet.test',
		'https://@motet.test',
		'javascript:',
		'data:text/plain,',
		'https:\\motet.test',
		'\n',
		'/settings/..',
		`${origin}/admin/%2e.`,
		`${origin}/.`
	]) {
		expect(parseTarget(prefix + root, origin), prefix).toBeNull();
	}

	expect(parseTarget(origin + root)).toBeNull();
});

// Ignoring an unknown segment, parameter or fragment can leak editor state or activate a different route.
it('rejects account actions, ambiguous places and extra state rather than truncating the link', () => {
	const lore = `${root}/lore?page=${rkey}`;
	const scene = `${root}/play/pier`;

	for (const path of [
		'/profile/player.test',
		'/profile/did:plc:',
		'/profile/did:plc:a%252fb',
		'/profile/did:plc:a%ff',
		`/profile/${player}#settings`,
		`/characters/${rkey}`,
		`/characters/public/${player}/czzzzzzzzzzzz`,
		'/w/player.test',
		'/play/continue',
		`${root}/settings`,
		`${root}/characters/new`,
		`${root}/play/%6eew`,
		`${root}/play/%2e%2e`,
		`${root}/play/one%2ftwo`,
		`${root}/play/__data.json`,
		`${root}/lore?new`,
		`${root}/lore?version=old`,
		`${lore}&page=${rkey}`,
		`${lore}&version=old`,
		`${lore}&q=notes`,
		`${lore}#article#edit`,
		`${lore}#section-0`,
		`${lore}#section-16385`,
		`${lore}#article%23edit`,
		`${lore}#article:~:text=secret`,
		`${scene}?from=0:0&from=1:1`,
		`${scene}?from=0:0&character=${player}`,
		`${scene}?from=-1:0`,
		`${scene}?from=4294967296:1`,
		`${scene}?from=2:9007199254740992`
	]) {
		expect(parseTarget(path, origin), path).toBeNull();
	}
});

// A picker must not manufacture a different valid link from an invalid record.
it('refuses to emit invalid IDs and unbound revisions instead of dropping them', () => {
	expect(targetPath({ kind: 'character', author, rkey, world: '' })).toBeNull();
	expect(targetPath({ kind: 'scene', world, scene: 'new' })).toBeNull();
	expect(targetPath({ kind: 'lore', world, version: 'bafyrei' + 'a'.repeat(52) })).toBeNull();
	expect(targetPath({ kind: 'profile', author: 'player.test' })).toBeNull();
});
