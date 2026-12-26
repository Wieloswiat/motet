import fc from 'fast-check';
import { expect, it } from 'vitest';
import { matches, optionDetail, pastedTarget, worldCards } from './options.js';
import { targetPath } from './targets.js';

const author = 'did:web:alice.example';
const world = 'did:web:harbour.example';
const rkey = '3mbw7n5hz2222';
const uri = `at://${author}/at.motet.pilot.character/${rkey}`;

const settings: Pick<fc.Parameters, 'seed' | 'path'> = {};

if (process.env.FC_SEED !== undefined) settings.seed = Number(process.env.FC_SEED);

if (process.env.FC_PATH !== undefined) settings.path = process.env.FC_PATH;

// Search and the World directory can show the same card with different metadata.
// A name, post count or mutable handle must not change its record identity.
it('keeps the author and key while adding only the selected World to a listed card', () => {
	fc.assert(
		fc.property(fc.domain(), fc.nat(), fc.string(), (handle, posts, epithet) => {
			const name = 'The Sailor';

			const card = {
				cid: 'card',
				uri,
				rkey,
				name,
				createdAt: '2026-03-01T10:00:00Z',
				sheet: { epithet }
			};

			const [listed] = worldCards(
				world,
				[{ author, card, handle, posts, sceneCount: 0, listingCid: 'listing' }],
				null
			);

			const [global] = matches('characters', [{ title: name, author, uri }], null);

			expect(targetPath(listed.target)).toBe(
				`/w/did%3Aweb%3Aharbour.example/characters/did%3Aweb%3Aalice.example/${rkey}`
			);
			expect(targetPath(global.target)).toBe(
				`/characters/public/did%3Aweb%3Aalice.example/${rkey}`
			);
		}),
		settings
	);
});

// Even a suffix can collide. A writer must be able to tell the two cards
// apart without copying either record key into the visible link label.
it('distinguishes one author’s identically named cards even on separate pages', () => {
	const title = 'The Sailor';

	const options = matches(
		'characters',
		[
			{ title, author, uri },
			{ title, author, uri: uri.replace(rkey, `4${rkey.slice(1)}`) }
		],
		null
	);

	const [first, second] = options;
	expect(optionDetail(first, options, false)).not.toBe(optionDetail(second, options, false));
	expect(optionDetail(first, [first], true)).not.toBe(optionDetail(second, [second], true));
	expect(options.map((item) => item.label)).toEqual([title, title]);
});

// A record key, author or title alone can't prove the record belongs to the target.
it('refuses profile impostors, cross-author cards and scenes from another World', () => {
	const title = 'Harbour';
	const other = 'did:web:bob.example';
	const profile = `at://${author}/at.motet.pilot.profile/self`;

	const scene = {
		world,
		title,
		scene: 'Pier',
		uri: `at://${world}/at.motet.pilot.scene/Pier`,
		archived: true
	};

	expect(
		matches(
			'people',
			[
				{ author, title, uri },
				{ author: other, title, uri: profile }
			],
			null
		)
	).toEqual([]);
	expect(matches('characters', [{ author: other, title, uri }], null)).toEqual([]);
	expect(
		matches(
			'scenes',
			[scene, { ...scene, world: other }, { ...scene, scene: 'Beach' }],
			null,
			world
		).map((item) => item.target)
	).toEqual([{ kind: 'scene', world, scene: 'Pier' }]);
});

// A pasted URL must not bypass World scope or the self-link exclusion. Treating an
// unsupported URL as ordinary text would leak its path and parameters to search.
it('accepts a pasted page only in its World and never searches unsupported addresses', () => {
	const site = 'https://motet.test';
	const path = `/w/${world}/lore?page=${rkey}`;
	const url = site + path;
	expect(pastedTarget(url, site, world)).toEqual({ kind: 'lore', world, page: rkey });
	expect(pastedTarget(url, site, world, rkey)).toBeNull();
	expect(pastedTarget(url, site, author)).toBeNull();
	expect(pastedTarget(path, site)).toBeNull();
	expect(pastedTarget(`https://elsewhere.test${path}`, site, world)).toBeNull();
	fc.assert(
		fc.property(fc.string(), (extra) => {
			expect(pastedTarget(`${url}&draft=${extra}`, site, world)).toBeNull();
			expect(pastedTarget(`/play/continue?scene=${extra}`, site, world)).toBeNull();
		}),
		settings
	);
});
