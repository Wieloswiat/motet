import { expect, it } from 'vitest';
import { accountReturn } from './account-return.js';

// A fresh login must resume the public scene without sharing the first reader's anchor or search.
it('keeps an encoded public World path but drops private state and ambiguous separators', () => {
	const route = { id: '/w/[world]/play/[scene]' } as const;
	const path = '/w/did%3Aplc%3Aamber/play/winter';
	const url = new URL(`${path}?from=0:8#reply`, 'https://motet.test');
	expect(accountReturn({ status: 200, route, url })).toBe(path);
	expect(accountReturn({ status: 404, route, url })).toBe('/');
	url.pathname = '/w/one%252Ftwo/play/winter';
	expect(accountReturn({ status: 200, route, url })).toBe('/');
	url.pathname = '/play/continue';
	expect(accountReturn({ status: 200, route: { id: '/play/continue' }, url })).toBe('/');
});
