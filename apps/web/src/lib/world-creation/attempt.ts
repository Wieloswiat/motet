import { membersWorldStatus } from './members-world-api.js';

function key(actor: string): string {
	return `motet.membersWorldAttempt.v2:${actor}`;
}

const uuid = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;

export type ConsentHint = 'granted' | 'denied' | 'retry' | null;

export function storedAttempt(actor: string): string | null {
	try {
		const attempt = sessionStorage.getItem(key(actor));

		return attempt && uuid.test(attempt) ? attempt : null;
	} catch {
		return null;
	}
}

export function keepAttempt(actor: string, attempt: string): void {
	const current = storedAttempt(actor);

	if (current && current !== attempt) throw new Error('Another World setup is active');
	sessionStorage.setItem(key(actor), attempt);
}

export function forgetAttempt(actor: string, attempt: string): void {
	if (storedAttempt(actor) === attempt) sessionStorage.removeItem(key(actor));
}

function pausedKey(actor: string): string {
	return `motet.pausedWorlds.v1:${actor}`;
}

// A new login can have the same DID but cannot take over an earlier session's setup.
// Keep only opaque references in this tab, never the draft or signed operation.
function readPaused(actor: string): string[] {
	const saved = sessionStorage.getItem(pausedKey(actor));

	return saved?.split(' ').filter((id) => uuid.test(id)) ?? [];
}

export function pausedAttempts(actor: string): string[] {
	try {
		return readPaused(actor);
	} catch {
		return [];
	}
}

export function pauseAttempt(actor: string, attempt: string): void {
	if (storedAttempt(actor) !== attempt) throw new Error('World setup changed');
	const paused = new Set(readPaused(actor));
	paused.add(attempt);
	sessionStorage.setItem(pausedKey(actor), [...paused].join(' '));
	forgetAttempt(actor, attempt);
}

export function resumePausedAttempt(actor: string, attempt: string): void {
	const paused = readPaused(actor);

	if (!paused.includes(attempt)) throw new Error('World setup unavailable');
	keepAttempt(actor, attempt);
	const rest = paused.filter((id) => id !== attempt);

	if (rest.length) sessionStorage.setItem(pausedKey(actor), rest.join(' '));
	else sessionStorage.removeItem(pausedKey(actor));
}

// Only AppView can confirm the original browser session and owner of a pre-switching draft.
export async function restoreOlderAttempt(actor: string): Promise<string | null> {
	const legacy = 'motet.membersWorldAttempt.v1';
	const attempt = sessionStorage.getItem(legacy);

	if (!attempt || !uuid.test(attempt)) return null;

	const status = await membersWorldStatus(actor, attempt);

	if (
		status.attempt !== attempt ||
		storedAttempt(actor) ||
		sessionStorage.getItem(legacy) !== attempt
	)
		return null;

	keepAttempt(actor, attempt);
	sessionStorage.removeItem(legacy);

	return attempt;
}

export function consentHint(url: URL, attempt: string): ConsentHint {
	const ids = url.searchParams.getAll('consentAttempt');
	const notices = url.searchParams.getAll('consent');
	const notice = notices[0];

	return ids.length === 1 &&
		ids[0] === attempt &&
		notices.length === 1 &&
		(notice === 'granted' || notice === 'denied' || notice === 'retry')
		? notice
		: null;
}
