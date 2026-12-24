import type { Page } from '$app/state';

// A returning account must not inherit consent attempts, search terms or a login URL.
const destinations = new Set([
	'/search',
	'/new-world',
	'/settings',
	'/inbox',
	'/profile/[author]',
	'/characters',
	'/characters/public/[author]/[rkey]',
	'/w/[world]',
	'/w/[world]/members',
	'/w/[world]/characters',
	'/w/[world]/characters/[author]/[rkey]',
	'/w/[world]/lore',
	'/w/[world]/settings',
	'/w/[world]/play',
	'/w/[world]/play/new',
	'/w/[world]/play/[scene]'
]);

export function accountReturn({ status, route, url }: Pick<Page, 'status' | 'route' | 'url'>) {
	return status === 200 &&
		destinations.has(route.id ?? '') &&
		/^\/(?!\/)(?:[\w./:~-]|%3a)+$/i.test(url.pathname)
		? url.pathname
		: '/';
}
