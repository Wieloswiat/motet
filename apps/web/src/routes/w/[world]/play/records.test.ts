import { describe, expect, it } from 'vitest';
import type { at_motet_pilot_querydefs } from '@motet/lexicons';
import { decodePost, decodeScene, isSceneKey } from './records.js';

const world = 'did:plc:world';

const scene: at_motet_pilot_querydefs.Record = {
	uri: 'at://did:plc:world/at.motet.pilot.scene/scene1',
	cid: 'bafy-scene',
	value: {
		$type: 'at.motet.pilot.scene',
		title: 'A scene',
		state: 'open',
		cast: ['did:plc:opener'],
		openedBy: 'did:plc:opener'
	}
};

const post: at_motet_pilot_querydefs.AdmittedPost = {
	admission: { uri: 'at://did:plc:world/at.motet.pilot.admission/one', cid: 'bafy-admission' },
	author: 'did:plc:opener',
	cid: 'bafy-post',
	uri: 'at://did:plc:opener/at.motet.pilot.post/one',
	place: { epoch: 0, seq: 0 },
	value: {
		$type: 'at.motet.pilot.post',
		body: 'A post',
		register: 'in-character',
		createdAt: '2026-01-01T00:00:00Z'
	}
};

describe('public scene record boundaries', () => {
	// Accepting dot segments, empty keys, oversize keys or disallowed characters
	// could turn untrusted AT-URIs into path traversal or broken route links.
	it('accepts valid ATProto record keys up to 512 bytes and rejects traversal or invalid characters', () => {
		expect(isSceneKey('a')).toBe(true);
		expect(isSceneKey('Az09._~:-')).toBe(true);
		expect(isSceneKey('k'.repeat(512))).toBe(true);

		for (const invalidKey of [
			'',
			'.',
			'..',
			'k'.repeat(513),
			'scene/child',
			'scene?query',
			'scene#frag',
			'scene space',
			'scene\nline',
			'prefix\nvalid'
		]) {
			expect(isSceneKey(invalidKey)).toBe(false);
		}
	});

	// A foreign World URI or malformed field in a scene record must return null
	// rather than rendering another World's record or crashing the page.
	it('decodes valid scenes for the exact World and rejects foreign URIs or invalid fields', () => {
		expect(decodeScene(scene, world)).toEqual({
			key: 'scene1',
			title: 'A scene',
			state: 'open',
			cast: ['did:plc:opener'],
			openedBy: 'did:plc:opener'
		});
		expect(
			decodeScene(
				{
					...scene,
					uri: `at://${world}/at.motet.pilot.scene/${'s'.repeat(512)}`
				},
				world
			)?.key
		).toHaveLength(512);

		for (const badUri of [
			`X${scene.uri}`,
			'at://did:plc:other/at.motet.pilot.scene/scene1',
			`at://${world}/at.motet.pilot.post/scene1`,
			`at://${world}/at.motet.pilot.scene/`,
			`at://${world}/at.motet.pilot.scene/.`,
			`at://${world}/at.motet.pilot.scene/..`,
			`${scene.uri}/../other`
		]) {
			expect(decodeScene({ ...scene, uri: badUri }, world)).toBeNull();
		}

		const validValue = {
			$type: 'at.motet.pilot.scene',
			title: 'A scene',
			state: 'open',
			cast: ['did:plc:opener'],
			openedBy: 'did:plc:opener'
		};

		// Ignoring a bad role would offer a narrator instead of an assigned character.
		const role = 'at://did:plc:opener/at.motet.pilot.character/3k6kycarnmw2x';

		for (const badValue of [
			null,
			undefined,
			'scene',
			[],
			{},
			{ ...validValue, $type: 'at.motet.pilot.post' },
			{ $type: validValue.$type, state: 'open', cast: [], openedBy: 'did:plc:opener' },
			{ ...validValue, title: 123 },
			{ $type: validValue.$type, title: 'A scene', cast: [], openedBy: 'did:plc:opener' },
			{ ...validValue, state: null },
			{ $type: validValue.$type, title: 'A scene', state: 'open', cast: [] },
			{ ...validValue, openedBy: false },
			{ $type: validValue.$type, title: 'A scene', state: 'open', openedBy: 'did:plc:opener' },
			{ ...validValue, characters: null },
			{ ...validValue, characters: role },
			{ ...validValue, characters: [role, role] },
			{ ...validValue, characters: [role.replace('opener', 'other')] },
			{ ...validValue, characters: [role + '/extra'] },
			{ ...validValue, cast: 'did:plc:opener' },
			{ ...validValue, cast: ['did:plc:opener', 42] }
		]) {
			expect(decodeScene({ ...scene, value: badValue }, world)).toBeNull();
		}
	});

	// A stale or malformed location must not erase the arc or strand a reader.
	it('preserves independent assignment keys without accepting paths or non-string values', () => {
		const location = '3k6kycarnmw2x';
		const arc = '3k6kycarnmw2y';

		const value = {
			$type: 'at.motet.pilot.scene',
			title: 'The harbour',
			state: 'open',
			cast: [],
			openedBy: 'did:plc:opener',
			location,
			arc
		};

		expect(decodeScene({ ...scene, value }, world)).toMatchObject({ location, arc });
		const bad = decodeScene({ ...scene, value: { ...value, location: '../port' } }, world);
		expect(bad?.arc).toBe(arc);
		expect(bad?.location).toBeUndefined();
		const other = decodeScene({ ...scene, value: { ...value, arc: [arc] } }, world);
		expect(other?.location).toBe(location);
		expect(other?.arc).toBeUndefined();
	});

	// An admitted post whose value is missing or has non-string fields must be
	// rejected rather than coercing untrusted objects into rendered post text.
	it('decodes valid admitted posts and rejects every malformed post value', () => {
		expect(decodePost(post)).toEqual({
			body: 'A post',
			register: 'in-character',
			createdAt: '2026-01-01T00:00:00Z'
		});

		const validValue = {
			$type: 'at.motet.pilot.post',
			body: 'A post',
			register: 'in-character',
			createdAt: '2026-01-01T00:00:00Z'
		};

		for (const badValue of [
			null,
			undefined,
			'post',
			[],
			{},
			{ ...validValue, $type: 'at.motet.pilot.scene' },
			{ $type: validValue.$type, register: 'in-character', createdAt: validValue.createdAt },
			{ ...validValue, body: { text: 'not a string' } },
			{ $type: validValue.$type, body: 'A post', createdAt: validValue.createdAt },
			{ ...validValue, register: 7 },
			{ $type: validValue.$type, body: 'A post', register: 'in-character' },
			{ ...validValue, createdAt: 1700000000 }
		]) {
			expect(decodePost({ ...post, value: badValue })).toBeNull();
		}
	});
});

// An untrusted character URI must not redirect a byline to somebody else’s
// sheet, or turn the path into a different route. The prose stays readable.
it('links only an in-character post to its own author’s character', () => {
	const rkey = '3k6kycarnmw2x';
	const uri = `at://${post.author}/at.motet.pilot.character/${rkey}`;

	const read = (character: string, register = 'in-character') =>
		decodePost({
			...post,
			value: {
				$type: 'at.motet.pilot.post',
				body: 'A post',
				createdAt: '2026-01-01T00:00:00Z',
				register,
				character
			}
		});

	expect(read(uri)?.characterKey).toBe(rkey);

	for (const value of [
		read(uri.replace(post.author, 'did:plc:else')),
		read(uri, 'out-of-character'),
		read(`${uri}/..`)
	]) {
		expect(value?.body).toBe('A post');
		expect(value?.characterKey).toBeUndefined();
	}
});

// A post can claim any outcome. Only the admission may supply faces and a total.
it('never promotes an author roll to an admitted result', () => {
	const claim = { count: 1, sides: 20, modifier: 0, faces: [20], total: 20 };

	const value = {
		$type: 'at.motet.pilot.post',
		body: 'Twenty!',
		register: 'out-of-character',
		createdAt: '2026-01-01T00:00:00Z',
		roll: claim
	};

	const admitted = { ...claim, faces: [1], total: 1 };
	expect(decodePost({ ...post, value })?.roll).toBeUndefined();
	expect(decodePost({ ...post, value, roll: admitted })?.roll).toEqual(admitted);
	expect(decodePost({ ...post, value, roll: { ...admitted, total: 20 } })?.roll).toBeUndefined();
});
