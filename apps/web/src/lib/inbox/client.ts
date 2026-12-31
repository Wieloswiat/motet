import {
	at_motet_pilot_inbox as inbox,
	at_motet_pilot_inboxread as read,
	at_motet_pilot_inboxsettings as settings,
	at_motet_pilot_inboxupdate as update
} from '@motet/lexicons';
import { procedure, query } from '#lib/api.js';

export type Inbox = inbox.InboxOutput;

export type Item = inbox.Item;

export function postKind(item: Item) {
	if (item.kind === 'reply') return { label: 'Reply to you', icon: 'reply' };

	if (item.kind === 'mention') return { label: 'Mentioned you', icon: 'alternate_email' };

	return { label: 'Post', icon: 'forum' };
}

export type Settings = settings.InboxSettingsOutput;

export type Subscription = settings.Subscription;

export type Patch = Pick<
	update.InboxUpdateInput,
	| 'world'
	| 'scene'
	| 'following'
	| 'clearUnavailable'
	| 'level'
	| 'player'
	| 'watching'
	| 'mentions'
	| 'email'
	| 'push'
	| 'quietStart'
	| 'quietEnd'
	| 'timeZone'
>;

export type Change = Patch | { id: string; read: boolean } | { all: true; read: true };

export type Save = (patch: Patch) => void;

export type Filter = 'all' | 'needs' | 'player' | 'watching' | 'unread';

export const levels = [
	['all', 'All posts', 'notifications_active'],
	['replies', 'Replies to me', 'reply'],
	['mute', 'Off', 'notifications_off']
] as const;

// Capture the account that owns the control. Never retry under a newly selected cookie.
function request(actor: string, signal: AbortSignal): RequestInit {
	return {
		mode: 'same-origin',
		redirect: 'error',
		cache: 'no-store',
		headers: { accept: 'application/json', 'X-Motet-Account': actor },
		signal: AbortSignal.any([signal, AbortSignal.timeout(15000)])
	};
}

async function get<T extends { actor: string }>(
	actor: string,
	signal: AbortSignal,
	method: string,
	params?: Record<string, string | number | undefined>
): Promise<T> {
	const result = await query<T>((url) => fetch(url, request(actor, signal)), method, params);

	if (result.actor !== actor) throw new Error('Inbox account changed');

	return result;
}

export async function messages(
	actor: string,
	signal: AbortSignal,
	filter: Filter | 'needsUnread',
	cursor?: string,
	limit = 25
): Promise<Inbox> {
	const page = await get<Inbox>(actor, signal, inbox.InboxNsid, { filter, cursor, limit });

	// Don’t label ordinary posts as alerts if an older server ignored the filter.
	if (
		filter === 'needsUnread' &&
		page.items.some((item) => item.read || (item.kind !== 'reply' && item.kind !== 'mention'))
	)
		throw new Error('Inbox returned unexpected posts');

	return page;
}

export function preferences(actor: string, signal: AbortSignal): Promise<Settings> {
	return get(actor, signal, settings.InboxSettingsNsid);
}

export async function change(actor: string, signal: AbortSignal, patch: Change) {
	const method = 'read' in patch ? read.InboxReadNsid : update.InboxUpdateNsid;
	const input: read.InboxReadInput | update.InboxUpdateInput = { ...patch, actor };

	const result = await procedure<typeof input, read.InboxReadOutput | update.InboxUpdateOutput>(
		method,
		input,
		AbortSignal.any([signal, AbortSignal.timeout(15000)]),
		actor
	);

	if (result.actor !== actor || result.ok !== true) throw new Error('Inbox change not confirmed');
}
