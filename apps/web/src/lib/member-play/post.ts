import type { RollRequest } from '#lib/components/dice.js';
import { procedure } from '#lib/api.js';
import type { Place } from './api.js';
import { tabAttempt } from './attempt.js';

const postMethod = 'at.motet.pilot.submitMembersPost';
const attempt = tabAttempt('motet.membersPostAttempt.v2');

export type Register = 'in-character' | 'out-of-character';

export type Refusal =
	| 'UnknownScene'
	| 'SceneClosed'
	| 'NotInCast'
	| 'InvalidCharacter'
	| 'Suspended'
	| 'AlreadyAdmitted'
	| 'StaleEdit'
	| 'SceneChanged';

export type AuthorProgress =
	| { status: 'prepared' | 'writeUnconfirmed' | 'awaitingAdmission' | 'admissionUnconfirmed' }
	| ({ status: 'admitted'; published?: true } & Place)
	| { status: 'refused'; reason: Refusal };

export type PostDraft = {
	attempt: string;
	selection: string;
	body: string;
	register: Register;
	memberCharacter?: string;
	roll?: RollRequest;
};

export function sendMemberPost(actor: string, draft: PostDraft) {
	return procedure<PostDraft & { action: 'send' }, AuthorProgress>(
		postMethod,
		{
			action: 'send',
			...draft
		},
		undefined,
		actor
	);
}

export function checkMemberPost(actor: string, action: 'status' | 'retry', attempt: string) {
	return procedure<{ action: typeof action; attempt: string }, AuthorProgress>(
		postMethod,
		{
			action,
			attempt
		},
		undefined,
		actor
	);
}

export const storedPostAttempt = attempt.read;
export const storePostAttempt = attempt.write;
