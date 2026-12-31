import { at_motet_pilot_submitmemberspost as submission } from '@motet/lexicons';
import { procedure } from '#lib/api.js';
import type { Place } from './api.js';
import { tabAttempt } from './attempt.js';

const postMethod = submission.SubmitMembersPostNsid;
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

export type PostDraft = Pick<
	submission.SubmitMembersPostInput,
	'memberCharacter' | 'npc' | 'roll' | 'rollPrompt'
> & {
	attempt: string;
	selection: string;
	body: string;
	register: Register;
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
