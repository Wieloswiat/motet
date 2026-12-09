import { procedure } from '#lib/api.js';
import { isOpaqueMemberId, type Place } from './api.js';

const postMethod = 'at.motet.pilot.submitMembersPost';
const attemptKey = 'motet.membersPostAttempt.v1';

export type Register = 'in-character' | 'out-of-character';

export type Refusal =
	| 'UnknownScene'
	| 'SceneClosed'
	| 'NotInCast'
	| 'Suspended'
	| 'AlreadyAdmitted'
	| 'StaleEdit'
	| 'SceneChanged';

export type AuthorProgress =
	| { status: 'prepared' | 'writeUnconfirmed' | 'awaitingAdmission' | 'admissionUnconfirmed' }
	| ({ status: 'admitted'; published?: true } & Place)
	| { status: 'refused'; reason: Refusal };

export type PostDraft = { attempt: string; selection: string; body: string; register: Register };

export function sendMemberPost(draft: PostDraft) {
	return procedure<PostDraft & { action: 'send' }, AuthorProgress>(postMethod, {
		action: 'send',
		...draft
	});
}

export function checkMemberPost(action: 'status' | 'retry', attempt: string) {
	return procedure<{ action: typeof action; attempt: string }, AuthorProgress>(postMethod, {
		action,
		attempt
	});
}

export function storedPostAttempt(): string | null {
	try {
		const attempt = sessionStorage.getItem(attemptKey);

		return attempt && isOpaqueMemberId(attempt) ? attempt : null;
	} catch {
		return null;
	}
}

export function storePostAttempt(attempt: string | null): void {
	try {
		if (attempt === null) sessionStorage.removeItem(attemptKey);
		else sessionStorage.setItem(attemptKey, attempt);
	} catch {
		// The current page can still check an attempt when tab storage is unavailable.
	}
}
