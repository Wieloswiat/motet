import {
	at_motet_pilot_getcharacter as sheet,
	at_motet_pilot_getlore as lore,
	at_motet_pilot_listcharacters as personal,
	at_motet_pilot_listworldcharacters as directory,
	type at_motet_pilot_loredefs as defs
} from '@motet/lexicons';
import { query, XrpcError } from '#lib/api.js';
import { plainText } from '#lib/links/inline.js';
import type { LinkTarget } from '#lib/links/targets.js';
import { visibleText } from '#lib/lore/article.js';
import { ancestors, pageTitle, type TreePage } from '#lib/lore/pages.js';
import { memberCharacters, type Character } from '#lib/member-play/characters.js';
import { memberLore } from '#lib/member-play/lore/api.js';
import type { Filters } from '#lib/moderation/api.js';
import { visibility } from '#lib/moderation/reading.js';
import { cardMatches, fields, validDraftSheet } from '../../routes/characters/card.js';
import { entryText, sheetText } from '../../routes/characters/safety.js';
import { ownCharacter } from '../../routes/w/[world]/play/[scene]/public-draft.js';

export type Shelf = 'sheets' | 'mine' | 'lore';

export interface Row {
	id: string;
	title: string;
	caption: string;
	revision: string;
	author?: string;
}

export interface Detail {
	row: Row;
	facts: defs.Fact[];
	target?: LinkTarget;
}

export interface Index {
	rows: Row[];
	cursor?: string;
}

export interface Scope {
	actor: string;
	world: string;
	audience: 'public' | 'members';
}

interface Request extends Scope {
	shelf: Shelf;
	cursor?: string;
	item?: Row;
	signal: AbortSignal;
	filters: Filters;
}

function available({ filters, world }: Request, row: Row, text = '') {
	return (
		visibility(filters, {
			author: row.author ?? world,
			text: `${row.title} ${row.caption} ${text}`
		}) === 'show'
	);
}

function details(request: Request, row: Row, facts: defs.Fact[], target?: LinkTarget): Detail {
	const { item } = request;

	// Never quote a replacement with the same name or fall back to yesterday’s revision.
	if (
		!item ||
		!row.revision ||
		row.revision !== item.revision ||
		row.id !== item.id ||
		row.author !== item.author ||
		row.title !== item.title ||
		!available(request, row, facts.map(({ label, value }) => `${label} ${value}`).join(' '))
	)
		throw new Error('Unconfirmed reference');

	return { row, facts, target };
}

function biography({ summary, sheet }: Character | personal.Card) {
	const facts: defs.Fact[] = [];

	if (summary) facts.push({ label: 'Summary', value: summary });

	if (sheet) {
		if (!validDraftSheet(sheet)) throw new Error('Unconfirmed sheet');

		for (const { key, label } of fields) {
			const value = sheet[key];

			if (value) facts.push({ label, value });
		}

		for (const { id, label } of sheet.fields ?? []) {
			const value = sheet.answers?.find((answer) => answer.id === id)?.value.join(', ');

			if (value) facts.push({ label, value });
		}
	}

	return facts;
}

function library<T extends TreePage>(
	request: Request,
	pages: T[],
	version: (page: T) => string
): Index {
	const index = new Map(pages.map((page) => [page.page, page]));

	const rows = pages.map((page) => ({
		id: page.page,
		title: page.title,
		caption:
			ancestors(page, index)
				.map((parent) => parent.title)
				.join(' › ') || (pageTitle(page, index) !== page.title ? page.page : ''),
		revision: version(page)
	}));

	return { rows: rows.filter((row) => available(request, row)) };
}

function pageDetail(request: Request, page: defs.Content & { page: string }, revision: string) {
	const { world, audience } = request;

	// Keep spoilers out of previews, quotes and local search. Don't activate links in the drawer.
	const body = visibleText(page.body)
		.map((block) => plainText(block, true, audience === 'public'))
		.join('\n\n');

	const facts = body ? [{ label: 'Page text', value: body }, ...page.info] : page.info;
	const row = { id: page.page, title: page.title, revision, caption: '' };

	return details(
		request,
		row,
		facts,
		audience === 'public' ? { kind: 'lore', world, page: page.page } : undefined
	);
}

function authorLabel(request: Request, author: string, handle?: string) {
	return author === request.actor ? 'You' : handle ? `@${handle}` : `Player …${author.slice(-6)}`;
}

async function members(request: Request): Promise<Index | Detail> {
	const { actor, world, item, signal, cursor, shelf } = request;
	const action = item ? 'get' : 'list';

	if (shelf === 'lore') {
		const result = await memberLore({ world, actor, action, page: item?.id }, signal);

		if (!result) throw new Error('Unconfirmed library');

		if (result.archived) throw new XrpcError(403, 'Forbidden', 'World archived');
		const { current, pages } = result;

		if (current) return pageDetail(request, current, current.revision);

		return library(request, pages, (page) => page.revision);
	}

	const result = await memberCharacters({ world, actor, action, id: item?.id, cursor }, signal);

	if (result.archived) throw new XrpcError(403, 'Forbidden', 'World archived');

	const rows = result.entries.map(({ id, name, author, revision }) => ({
		id,
		title: name,
		author,
		revision,
		caption: authorLabel(request, author)
	}));

	if (item) {
		if (rows.length !== 1) throw new Error('Unconfirmed character');

		return details(request, rows[0], biography(result.entries[0]));
	}

	return { rows: rows.filter((row) => available(request, row)), cursor: result.cursor };
}

async function published(request: Request): Promise<Index | Detail> {
	const { actor, world, item, signal, cursor, shelf } = request;

	const bounded: typeof fetch = (url, init) =>
		fetch(url, {
			...init,
			mode: 'same-origin',
			cache: 'no-store',
			redirect: 'error',
			referrerPolicy: 'origin',
			headers:
				init?.credentials === 'omit'
					? init.headers
					: { accept: 'application/json', 'X-Motet-Account': actor },
			signal: AbortSignal.any([signal, AbortSignal.timeout(8000)])
		});

	if (shelf === 'lore') {
		const { pages, current } = await query<lore.GetLoreOutput>(bounded, lore.GetLoreNsid, {
			world,
			page: item?.id
		});

		if (item) {
			if (!current || !pages.some((page) => page.page === current.page && page.cid === current.cid))
				throw new Error('Unconfirmed page');

			return pageDetail(request, current, current.cid);
		}

		return library(request, pages, (page) => page.cid);
	}

	const mine = shelf === 'mine';

	const data = mine
		? await ownCards(bounded, actor, item, cursor)
		: await query<directory.ListWorldCharactersOutput>(bounded, directory.ListWorldCharactersNsid, {
				world,
				cursor,
				author: item?.author,
				rkey: item?.id
			});

	const rows: Row[] = [];

	for (const entry of data.characters) {
		const { card, author, handle } = entry;

		if (!cardMatches(card, author, card.rkey) || !ownCharacter(author, card.uri))
			throw new Error('Unconfirmed card');

		const row = {
			id: card.rkey,
			title: card.name,
			caption: authorLabel(request, author, handle),
			revision: card.cid,
			author
		};

		const text = request.filters.words.length
			? 'posts' in entry
				? entryText(entry)
				: sheetText(card)
			: '';

		if (available(request, row, text)) rows.push(row);
	}

	if (item) {
		if (rows.length !== 1 || data.characters.length !== 1)
			throw new Error('Unconfirmed public character');

		return details(request, rows[0], biography(data.characters[0].card), {
			kind: 'character',
			author: data.characters[0].author,
			rkey: rows[0].id,
			world: mine ? undefined : world
		});
	}

	return { rows, cursor: data.cursor };
}

async function ownCards(fetcher: typeof fetch, author: string, item?: Row, cursor?: string) {
	const data = item
		? {
				characters: [
					await query<sheet.GetCharacterOutput>(fetcher, sheet.GetCharacterNsid, { rkey: item.id })
				],
				cursor: undefined
			}
		: await query<personal.ListCharactersOutput>(fetcher, personal.ListCharactersNsid, { cursor });

	return {
		characters: data.characters.map((card) => ({ card, author, handle: undefined })),
		cursor: data.cursor
	};
}

export function read(request: Request) {
	if (visibility(request.filters, { author: request.world, text: '' }) !== 'show')
		throw new Error('World unavailable');

	return request.audience === 'members' ? members(request) : published(request);
}
