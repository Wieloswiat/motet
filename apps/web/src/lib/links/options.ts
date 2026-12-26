import {
	at_motet_pilot_profile as profile,
	at_motet_pilot_scene as scene,
	type at_motet_pilot_search as search,
	type at_motet_pilot_listworldcharacters as directory,
	type at_motet_pilot_loredefs as lore
} from '@motet/lexicons';
import { ancestors, pageTitle } from '#lib/lore/pages.js';
import type { Filters } from '#lib/moderation/api.js';
import { visibility } from '#lib/moderation/reading.js';
import { validWorldHandle } from '#lib/motet/world-name.js';
import { entryText } from '../../routes/characters/safety.js';
import { ownCharacter } from '../../routes/w/[world]/play/[scene]/public-draft.js';
import { reference } from './inline.js';
import { parseTarget, type LinkTarget } from './targets.js';

export type Kind = 'people' | 'characters' | 'scenes' | 'lore';

export interface Choice {
	target: LinkTarget;
	title: string;
	detail: string;
	label: string;
	profileHandle?: string;
}

// Distinguish ordinary search text from an unsupported address. Never fall back
// to searching the text of a private, malformed or off-site URL.
export function pastedTarget(text: string, origin: string, world?: string, excludePage?: string) {
	if (!/[/\\]|%2f|(?:https?|javascript|data):/i.test(text)) return undefined;
	const target = parseTarget(text, origin);

	if (!target || ('world' in target && target.world && target.world !== world)) return null;

	if (target.kind === 'lore' && target.page && target.page === excludePage) return null;

	return target;
}

// A picker has no reveal control. Only fully visible choices can be selected.
export function selectable(filters: Filters | null, { target, title, detail }: Choice) {
	const author = 'author' in target ? target.author : target.world;

	if (
		target.kind === 'character' &&
		target.world &&
		visibility(filters, { author: target.world, text: '' }) !== 'show'
	)
		return false;

	return visibility(filters, { author, text: `${title} ${detail}` }) === 'show';
}

export function choice(
	target: LinkTarget,
	title: string,
	detail: string,
	label = title,
	profileHandle?: string
): Choice[] {
	return reference(label, target) ? [{ target, title, detail, label, profileHandle }] : [];
}

function player(author: string, handle?: string) {
	return validWorldHandle(handle) ? `@${handle}` : author;
}

// A namesake can be on another page. Show the key in the picker only;
// the inserted label stays the character’s name.
export function optionDetail(item: Choice, options: Choice[], paginated: boolean) {
	const { target, title, detail } = item;

	if (target.kind !== 'character') return detail;

	const ambiguous =
		paginated ||
		options.some(
			(other) =>
				other.target.kind === 'character' &&
				other.target.author === target.author &&
				other.target.rkey !== target.rkey &&
				other.title === title
		);

	return ambiguous ? `${detail} · ${target.rkey}` : detail;
}

export function profileChoice(author: string, title: string, handle?: string) {
	const detail = player(author, handle);
	const profileHandle = validWorldHandle(handle) ? handle : undefined;

	return choice(
		{ kind: 'profile', author },
		title,
		detail,
		profileHandle ? detail : title,
		profileHandle
	);
}

export function worldCards(
	world: string,
	entries: directory.Entry[],
	filters: Filters | null
): Choice[] {
	return entries.flatMap((entry) => {
		const { author, handle, card } = entry;

		if (!ownCharacter(author, card.uri) || !card.uri.endsWith(`/${card.rkey}`)) return [];

		if (
			visibility(filters, { author, text: filters?.words.length ? entryText(entry) : '' }) !==
			'show'
		)
			return [];
		const detail = [card.sheet?.epithet, player(author, handle)].filter(Boolean).join(' · ');

		return choice({ kind: 'character', world, author, rkey: card.rkey }, card.name, detail);
	});
}

export function matches(
	kind: Exclude<Kind, 'lore'>,
	hits: search.Hit[],
	filters: Filters | null,
	world?: string
): Choice[] {
	return hits.flatMap(({ author, authorHandle, title, uri, ...hit }) => {
		if (hit.labeled || visibility(filters, { author, text: hit.snippet ?? '' }) !== 'show')
			return [];

		if (kind === 'scenes') {
			if (
				!world ||
				hit.world !== world ||
				!hit.scene ||
				uri !== `at://${world}/${scene.SceneNsid}/${hit.scene}`
			)
				return [];

			const detail = [hit.snippet, hit.archived ? 'Closed' : '', hit.scene]
				.filter(Boolean)
				.join(' · ');

			return choice({ kind: 'scene', world, scene: hit.scene }, title, detail);
		}

		if (!author) return [];

		if (kind === 'people') {
			if (uri !== `at://${author}/${profile.ProfileNsid}/self`) return [];

			return profileChoice(author, title, authorHandle);
		}

		const rkey = uri.split('/').at(-1);

		return rkey && ownCharacter(author, uri)
			? choice({ kind: 'character', author, rkey }, title, player(author, authorHandle))
			: [];
	});
}

export function lorePages(world: string, pages: lore.Summary[], excludePage?: string): Choice[] {
	const index = new Map(pages.map((page) => [page.page, page]));

	return pages.flatMap((page) => {
		if (page.page === excludePage) return [];

		const path = ancestors(page, index)
			.map(({ title }) => title)
			.join(' › ');

		return choice(
			{ kind: 'lore', world, page: page.page },
			pageTitle(page, index),
			path,
			page.title
		);
	});
}
