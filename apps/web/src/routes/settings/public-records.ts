import {
	at_motet_pilot_accountrecords as list,
	at_motet_pilot_character as character,
	at_motet_pilot_post as post,
	at_motet_pilot_profile as profile,
	at_motet_pilot_removeaccountrecord as remove,
	at_motet_pilot_theme as theme
} from '@motet/lexicons';
import { query, XrpcError } from '#lib/api.js';
import { recordObject } from '#lib/moderation/reading.js';
import { byteLength, isString } from '#lib/text.js';
import { isSceneKey } from '../w/[world]/play/records.js';

export const collections = [
	{ id: post.PostNsid, label: 'Posts' },
	{ id: character.CharacterNsid, label: 'Characters' },
	{ id: profile.ProfileNsid, label: 'Profile' },
	{ id: theme.ThemeNsid, label: 'Themes' }
] as const;

export type Collection = (typeof collections)[number];

export type Page = list.AccountRecordsOutput;

export type Entry = list.AccountRecord;

function request(actor: string, signal: AbortSignal): RequestInit {
	return {
		mode: 'same-origin',
		redirect: 'error',
		cache: 'no-store',
		headers: { accept: 'application/json', 'X-Motet-Account': actor },
		signal: AbortSignal.any([signal, AbortSignal.timeout(35_000)])
	};
}

export async function readPage(
	actor: string,
	collection: Collection,
	cursor: string | undefined,
	signal: AbortSignal
): Promise<Page> {
	const page = await query<Page>(
		(url) => fetch(url, request(actor, signal)),
		list.AccountRecordsNsid,
		{ collection: collection.id, cursor }
	);

	const next = page.cursor;

	if (
		!Array.isArray(page.records) ||
		page.records.length > 10 ||
		(next !== undefined && (!isString(next) || !next || byteLength(next) > 512 || next === cursor))
	)
		throw new Error('Invalid records page');

	const prefix = `at://${actor}/${collection.id}/`;
	const seen = new Set<string>();

	const records = page.records.map(({ uri, cid, value }) => {
		if (
			!isString(uri) ||
			!uri.startsWith(prefix) ||
			!isSceneKey(uri.slice(prefix.length)) ||
			seen.has(uri) ||
			!isString(cid) ||
			!cid ||
			!recordObject(value) ||
			!('$type' in value) ||
			value.$type !== collection.id
		)
			throw new Error('Unexpected public record');
		seen.add(uri);

		return { uri, cid, value };
	});

	return { records, cursor: next };
}

export async function removeEntry(actor: string, { uri, cid }: Entry, signal: AbortSignal) {
	const init = request(actor, signal);
	const input: remove.RemoveAccountRecordInput = { uri, cid };

	const response = await fetch(`/xrpc/${remove.RemoveAccountRecordNsid}`, {
		...init,
		method: 'POST',
		headers: { ...init.headers, 'content-type': 'application/json' },
		body: JSON.stringify(input)
	});

	if (!response.ok) {
		const failure: { error: string } = await response.json();
		throw new XrpcError(response.status, failure.error, 'Could not confirm deletion');
	}

	const receipt: remove.RemoveAccountRecordOutput = await response.json();

	if (receipt.uri !== uri || receipt.cid !== cid) throw new Error('Wrong deletion receipt');
}

export function textOf({ value }: Entry): string {
	if (!recordObject(value) || !('$type' in value)) return '';

	if (value.$type === post.PostNsid)
		return 'body' in value && isString(value.body) ? value.body : '';
	const parts: string[] = [];

	if (value.$type === profile.ProfileNsid) {
		if ('displayName' in value && isString(value.displayName)) parts.push(value.displayName);

		if ('pronouns' in value && isString(value.pronouns)) parts.push(value.pronouns);

		if ('description' in value && isString(value.description)) parts.push(value.description);
	} else if (value.$type === character.CharacterNsid) {
		if ('name' in value && isString(value.name)) parts.push(value.name);

		if ('summary' in value && isString(value.summary)) parts.push(value.summary);

		if ('sheet' in value && recordObject(value.sheet)) {
			for (const [field, text] of Object.entries(value.sheet)) {
				if (isString(text)) parts.push(`${field}: ${text}`);
			}
		}
	}

	if (value.$type === theme.ThemeNsid && 'name' in value && isString(value.name))
		parts.push(value.name);

	return parts.join('\n\n');
}

export function createdAt({ value }: Entry): string {
	return recordObject(value) && 'createdAt' in value && isString(value.createdAt)
		? value.createdAt
		: '';
}

// Keep untrusted prose, including HTML, images and backticks, inside Markdown code blocks.
function literal(text: string): string {
	return text.replaceAll(/\r\n?/g, '\n').replaceAll(/^/gm, '    ');
}

export function exportPage(
	collection: Collection,
	records: Entry[],
	pageNumber: number,
	format: 'JSON' | 'Markdown'
): Blob {
	if (format === 'JSON') {
		return new Blob(
			[JSON.stringify({ collection: collection.id, page: pageNumber, records }, null, 2)],
			{ type: 'application/json' }
		);
	}

	const sections = [`# Public ${collection.label.toLowerCase()} · Page ${pageNumber}`];

	for (const [index, record] of records.entries()) {
		sections.push(
			`## Record ${index + 1}`,
			literal(`${record.uri}\n${record.cid}\n${createdAt(record)}`),
			literal(textOf(record))
		);
	}

	return new Blob([sections.join('\n\n')], { type: 'text/markdown;charset=utf-8' });
}
