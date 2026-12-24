import type { at_motet_pilot_loredefs as lore } from '@motet/lexicons';

export function ancestors(entry: lore.Summary, pages: Map<string, lore.Summary>) {
	const seen = new Set([entry.page]);
	const trail: lore.Summary[] = [];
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

export interface Branch {
	page: lore.Summary;
	children: Branch[];
}

// A projection may be between updates. Keep orphans reachable, and break cycles
// rather than recursing forever or hiding the entire branch.
export function branches(pages: lore.Summary[]): Branch[] {
	const children = Map.groupBy(pages, (p) => p.parent);
	const ids = new Set(pages.map((p) => p.page));
	const seen = new Set<string>();

	function add(result: Branch[], page: lore.Summary) {
		if (seen.has(page.page)) return;
		seen.add(page.page);
		const branch: Branch = { page, children: [] };
		result.push(branch);

		for (const child of children.get(page.page) ?? []) add(branch.children, child);
	}

	const roots: Branch[] = [];

	for (const page of pages) {
		if (!page.parent || !ids.has(page.parent)) add(roots, page);
	}

	for (const page of pages) add(roots, page);

	return roots;
}
