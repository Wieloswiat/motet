import { expect, it } from 'vitest';
import { parameters, readSearch } from './search.js';

// A cursor must not restart a broader query or expose labeled posts omitted from page one.
it('keeps operators, dates and opt-ins attached to the same search across pages', () => {
	const first = readSearch(
		new URLSearchParams({
			kind: 'posts',
			q: 'world:@shore.example.net "Night & Day" by:did:plc:writer as:"María León" lane:ic',
			genre: 'Mystery, Fantasy',
			language: 'en,pl',
			from: '2026-01-01',
			to: '2026-02-01',
			archived: 'false',
			sort: 'oldest'
		})
	);

	expect(first).toMatchObject({
		q: 'Night & Day',
		exact: true,
		by: 'did:plc:writer',
		world: '@shore.example.net',
		character: 'María León',
		lane: 'ic',
		issue: ''
	});
	const page = parameters(first, 'posts', '24');
	expect(page.has('spoilers')).toBe(false);
	expect(readSearch(new URLSearchParams(page.toString()))).toEqual(first);
});

// Silently dropping a lane would include unrelated pages with no speaking character.
it('excludes groups that cannot honor a speaking filter even when entered on the Lore tab', () => {
	const search = readSearch(new URLSearchParams({ kind: 'lore', q: 'ferry lane:ic' }));
	expect(search.lane).toBe('ic');
	expect(search.groups).toContain('posts');
	expect(search.groups).not.toContain('lore');
	expect(search.groups).not.toContain('worlds');
});

// Dropping the quotes on the next page could turn a literal mention into another account filter.
it('keeps quoted operator text literal when moving from All to a specific result type', () => {
	const first = readSearch(new URLSearchParams({ kind: 'all', q: '"by:@shore.example.net"' }));
	const posts = readSearch(parameters(first, 'posts'));
	expect(posts).toMatchObject({ q: 'by:@shore.example.net', by: '', exact: true, issue: '' });
});

// Two competing sources for a filter must not silently widen or redirect a search.
it.each(['by:@bob.example.net', 'as:"broken quote', 'lane:down', 'world:'])(
	'rejects invalid or conflicting filters: %s',
	(q) => {
		const search = readSearch(new URLSearchParams({ kind: 'posts', by: '@alice.example.net', q }));
		expect(search.issue).not.toBe('');
	}
);
