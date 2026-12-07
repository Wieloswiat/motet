import { describe, expect, it } from 'vitest';
import { parseWorldTarget } from './world-target.js';

describe('home World navigation target validation', () => {
	// Accepting URLs, path traversal segments or empty strings would navigate to
	// unintended routes instead of `/w/[world]`.
	it('normalizes handles and DIDs while rejecting empty or path-like inputs', () => {
		expect(parseWorldTarget('  my-world.motet.test  ')).toEqual({
			ok: true,
			actor: 'my-world.motet.test'
		});
		expect(parseWorldTarget(' @my-world.motet.test ')).toEqual({
			ok: true,
			actor: 'my-world.motet.test'
		});
		expect(parseWorldTarget('did:plc:cbkjy5n7bk3ax2wplmtjofq2')).toEqual({
			ok: true,
			actor: 'did:plc:cbkjy5n7bk3ax2wplmtjofq2'
		});

		for (const blank of ['', '   ', '@', '  @  ']) {
			expect(parseWorldTarget(blank)).toEqual({
				ok: false,
				message: 'Enter a World handle or DID.'
			});
		}

		for (const pathLike of [
			'.',
			'..',
			'@..',
			'https://motet.test/w/world',
			'world/play',
			'world?scene=1',
			'world#top',
			'world\\other',
			'two words'
		]) {
			expect(parseWorldTarget(pathLike)).toEqual({
				ok: false,
				message: 'Enter a World handle or DID, not a URL or path.'
			});
		}
	});
});
