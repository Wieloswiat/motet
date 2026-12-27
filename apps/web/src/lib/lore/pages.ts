import type { at_motet_pilot_loredefs as lore } from '@motet/lexicons';

export type TreePage = Pick<lore.Summary, 'page' | 'parent' | 'title' | 'stub' | 'matches'>;

export const pageLimit = 256;

export function ancestors(entry: TreePage, pages: ReadonlyMap<string, TreePage>) {
	const seen = new Set([entry.page]);
	const trail: TreePage[] = [];
	let parent = entry.parent;

	while (parent && !seen.has(parent)) {
		const page = pages.get(parent);

		if (!page) break;
		seen.add(parent);
		trail.push(page);
		parent = page.parent;
	}

	return trail.reverse();
}

export function pageTitle(page: TreePage, index: ReadonlyMap<string, TreePage>): string {
	for (const other of index.values()) {
		if (other.title === page.title && other.page !== page.page)
			return `${page.title} · ${page.page}`;
	}

	return page.title;
}

export function qualifiedTitle(page: TreePage, index: ReadonlyMap<string, TreePage>): string {
	const path = ancestors(page, index).map((parent) => parent.title);
	path.push(pageTitle(page, index));

	return path.join(' › ');
}

export async function copyLink(path: string): Promise<{ path: string; manual?: string }> {
	const url = new URL(path, location.origin).href;

	try {
		await navigator.clipboard.writeText(url);

		return { path };
	} catch {
		return { path, manual: url };
	}
}

export interface Branch {
	page: TreePage;
	children: Branch[];
}

// A projection may be between updates. Keep orphans reachable, and break cycles
// rather than recursing forever or hiding the entire branch.
export function branches(pages: TreePage[], filtered: boolean): Branch[] {
	const children = Map.groupBy(pages, (p) => p.parent);
	const ids = new Set(pages.map((p) => p.page));
	const seen = new Set<string>();

	function add(result: Branch[], page: TreePage) {
		if (seen.has(page.page)) return;
		seen.add(page.page);
		const branch: Branch = { page, children: [] };

		for (const child of children.get(page.page) ?? []) add(branch.children, child);

		if (!filtered || page.matches || branch.children.length) result.push(branch);
	}

	const roots: Branch[] = [];

	for (const page of pages) {
		if (!page.parent || !ids.has(page.parent)) add(roots, page);
	}

	for (const page of pages) add(roots, page);

	return roots;
}
