import { describe, expect, it } from 'vitest';
import { worldAddress } from './world-target.js';

describe('World address navigation', () => {
	// Treating every single word as an actor would redirect ordinary names or partial handles to a 404.
	it('opens explicit addresses but keeps partial handles and World names searchable', () => {
		expect(worldAddress('  @my-world.motet.test  ')).toBe('my-world.motet.test');
		expect(worldAddress('did:plc:cbkjy5n7bk3ax2wplmtjofq2')).toBe(
			'did:plc:cbkjy5n7bk3ax2wplmtjofq2'
		);

		for (const term of [
			'',
			'Keep',
			'Amber Keep',
			'worlds.motet',
			'@keep',
			'@keep.',
			'@keep..test',
			'@HANDLE.invalid'
		]) {
			expect(worldAddress(term)).toBeNull();
		}
	});

	// A path or escaped separator must never control the redirect target, even after an address prefix.
	it('never treats URLs or path segments as direct addresses', () => {
		for (const path of [
			'.',
			'..',
			'https://other.example',
			'world/other',
			'a?scene=1',
			'a#top',
			'world\\other',
			'%2f..'
		]) {
			expect(worldAddress(`@${path}.test`)).toBeNull();
			expect(worldAddress(`did:plc:world/${path}`)).toBeNull();
		}
	});
});
