import { storedWorldDid, validWorldHandle } from '#lib/motet/world-name.js';
import { byteLength } from '#lib/text.js';

export const kinds = ['worlds', 'posts', 'scenes', 'lore', 'characters', 'people'] as const;

export type Kind = (typeof kinds)[number];

export const tabs = {
	all: { label: 'All', icon: 'search' },
	worlds: { label: 'Worlds', icon: 'public' },
	posts: { label: 'Posts', icon: 'forum' },
	scenes: { label: 'Scenes', icon: 'auto_stories' },
	lore: { label: 'Lore', icon: 'menu_book' },
	characters: { label: 'Characters', icon: 'group' },
	people: { label: 'People', icon: 'person' }
};

export type Tab = keyof typeof tabs;

function choices(value: string) {
	return [
		...new Set(
			value
				.split(',')
				.map((item) => item.trim())
				.filter(Boolean)
		)
	];
}

/** Promote operators into the same editable fields used by the filter panel. */
export function readSearch(params: URLSearchParams) {
	const field = (name: string) => params.get(name)?.trim() ?? '';
	const raw = field('q');

	const values = {
		world: field('world'),
		by: field('by'),
		as: field('character'),
		lane: field('lane')
	};

	const words: string[] = [];
	let issue = '';
	let exact = field('exact') === 'true';
	let phrase = false;

	for (const token of raw.matchAll(/(?:^|\s)(?:(world|by|as|lane):)?("[^"]*"(?=\s|$)|\S+)/gu)) {
		const [, key, value] = token;
		const quoted = value.startsWith('"') && value.endsWith('"') && value.length > 1;
		const text = quoted ? value.slice(1, -1).trim() : value;

		if (value.startsWith('"') && !quoted) issue = 'Close the quotation marks in your search.';

		if (key === 'by' || key === 'as' || key === 'world' || key === 'lane') {
			if (!text || (values[key] && values[key] !== text)) issue = `Choose one value for “${key}:”.`;
			else values[key] = text;
		} else {
			if (/^(?:world|by|as|lane):$/.test(value) || !text)
				issue = 'Enter a value for each search operator.';
			phrase ||= quoted;
			words.push(text);
		}
	}

	if (phrase && words.length !== 1)
		issue = 'Use one quoted phrase, or leave all the words unquoted.';
	exact ||= phrase;

	if (!exact && words.length > 16) issue = 'Search for up to 16 words or one exact phrase.';

	if (byteLength(raw) > 2048) issue = 'Shorten the search to 2,048 bytes or fewer.';

	if (byteLength(values.as) > 640) issue = 'Shorten the character name to 640 bytes or fewer.';

	for (const address of [values.by, values.world]) {
		if (address && !validWorldHandle(address.replace(/^@/, '')) && !storedWorldDid(address)) {
			issue = 'Use a full handle or DID for Worlds and authors.';
		}
	}

	if (values.lane && values.lane !== 'ic' && values.lane !== 'ooc')
		issue = 'Use lane:ic or lane:ooc.';
	const from = field('from');
	const to = field('to');

	if (to && from > to) issue = 'The end date must be on or after the start date.';
	const genre = choices(field('genre'));
	const language = choices(field('language'));

	if (genre.length > 12 || language.length > 12) issue = 'Choose up to 12 languages and 12 genres.';

	if (byteLength(genre.join(',')) > 2048 || byteLength(language.join(',')) > 512)
		issue = 'Shorten the list of genres or languages.';
	const tab = field('kind');
	const spoilers = tab !== 'lore' && field('spoilers') === 'true';
	const archived = tab === 'lore' || field('archived') !== 'false';

	// Dropping a filter for one group would broaden the search without the reader asking.
	const speaking = Boolean(values.as || values.lane);

	const available = kinds.filter((kind) => {
		if (kind === 'worlds') return !speaking && !values.by && !from && !to && archived && !spoilers;

		return kind !== 'lore' || !speaking;
	});

	if (tab && tab !== 'all' && !kinds.some((kind) => kind === tab)) issue = 'Choose a result type.';
	const selected = available.find((kind) => kind === (tab || 'worlds'));

	return {
		kind: selected ?? ('all' as const),
		groups: selected ? [selected] : available,
		issue,
		q: issue ? raw : words.join(' '),
		phrase,
		exact,
		world: values.world,
		by: values.by,
		character: values.as,
		lane: values.lane === 'ic' || values.lane === 'ooc' ? values.lane : '',
		from,
		to,
		genre,
		language,
		spoilers,
		archived,
		sort: field('sort') || 'relevance'
	};
}

export type Search = ReturnType<typeof readSearch>;

/** A quoted phrase may itself contain an operator. Keep it literal when clearing other filters. */
export function queryText(search: Search) {
	return search.phrase && !search.issue ? `"${search.q}"` : search.q;
}

/** Serialize only supported fields. Paging and saved searches must retain the same audience and filters. */
export function parameters(search: Search, kind: Tab = search.kind, cursor?: string) {
	const params = new URLSearchParams({ kind });

	if (search.q) params.set('q', queryText(search));

	if (search.world) params.set('world', search.world);

	if (search.genre.length) params.set('genre', search.genre.join(','));

	if (search.language.length) params.set('language', search.language.join(','));

	if (search.exact) params.set('exact', 'true');

	if (cursor) params.set('cursor', cursor);

	if (kind !== 'worlds') {
		for (const field of ['by', 'character', 'lane', 'from', 'to'] as const) {
			if (kind === 'lore' && (field === 'character' || field === 'lane')) continue;

			if (search[field]) params.set(field, search[field]);
		}

		if (kind !== 'lore') {
			if (search.spoilers) params.set('spoilers', 'true');

			if (!search.archived) params.set('archived', 'false');
		}

		if (search.sort !== 'relevance') params.set('sort', search.sort);
	}

	return params;
}
