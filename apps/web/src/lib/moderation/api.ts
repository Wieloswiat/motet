import { flushSync, onMount } from 'svelte';
import {
	at_motet_pilot_moderation as moderation,
	at_motet_pilot_moderationsafety as safety
} from '@motet/lexicons';
import { procedure } from '#lib/api.js';
import { byteLength, isString } from '#lib/text.js';

export type Report = moderation.Report;

export type Submission = moderation.ModerationInput;

export interface ReportTarget {
	actor: string;
	subject: string;
	post?: { uri: string; cid: string; excerpt?: string };
	handle?: string;
}

export type Filters = safety.ModerationSafetyOutput;

export const reasons = [
	['rules', 'Breaks this World’s rules or content lines'],
	['harassment', 'Harassment, hate or trolling'],
	['sexual', 'Unwanted sexual content'],
	['spam', 'Spam or a scam'],
	['impersonation', 'Pretending to be someone else'],
	['danger', 'Threats, or someone may be in danger'],
	['other', 'Something else']
] as const;

const segments = new Intl.Segmenter(undefined, { granularity: 'grapheme' });

export function measureNote(note: string) {
	if (byteLength(note) > 8000) return { error: 'Over 8,000 bytes' };

	if (/\p{Cc}/u.test(note.replaceAll(/[\t\r\n]/g, '')))
		return { error: 'Remove control characters from the note.' };
	const count = [...segments.segment(note)].length;

	return { count, error: count > 2000 ? 'Use up to 2,000 characters.' : undefined };
}

export function reports(input: Submission, signal: AbortSignal) {
	return procedure<Submission, moderation.ModerationOutput>(
		moderation.ModerationNsid,
		input,
		AbortSignal.any([signal, AbortSignal.timeout(20000)]),
		input.actor
	);
}

export async function filters(input: safety.ModerationSafetyInput, signal: AbortSignal) {
	const result = await procedure<safety.ModerationSafetyInput, Filters>(
		safety.ModerationSafetyNsid,
		input,
		AbortSignal.any([signal, AbortSignal.timeout(20000)]),
		input.actor
	);

	if (
		!isString(result.revision) ||
		!result.revision ||
		![result.words, result.muted, result.blocked].every(
			(values) => Array.isArray(values) && values.every(isString)
		) ||
		!['show', 'warn', 'hide'].includes(result.content) ||
		!['warn', 'hide'].includes(result.spoilers)
	)
		throw new Error('Missing safety settings');

	return result;
}

// A frozen page or a late response must not reopen an operator’s case for the next account.
export function clearOnLeave(clear: () => void) {
	const controller = new AbortController();
	const { signal } = controller;
	onMount(() => {
		const leave = () => {
			controller.abort();
			flushSync(clear);
		};

		window.addEventListener('motet:stale-account', leave, { signal });
		window.addEventListener('motet:leaving-account', leave, { signal });
		window.addEventListener('pagehide', leave, { signal });

		return () => controller.abort();
	});

	return signal;
}
