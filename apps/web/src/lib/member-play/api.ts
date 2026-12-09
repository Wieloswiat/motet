import {
	at_motet_pilot_openmembersscene as open,
	at_motet_pilot_startmembersceneconsent as rosterConsent
} from '@motet/lexicons';
import { procedure } from '#lib/api.js';

export const memberSceneStatusMethod = 'at.motet.pilot.getMemberSceneContinuation';
const continuationMethod = 'at.motet.pilot.memberSceneContinuation';
const openMethod = 'at.motet.pilot.openAndSelectMemberScene';
const readMethod = 'at.motet.pilot.readMemberScene';

const phases = ['opening', 'selected', 'authorizing', 'ready', 'denied', 'retry'] as const;
const opaqueId = /^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/;

export function isOpaqueMemberId(id: string): boolean {
	return opaqueId.test(id);
}

export type MemberSceneChoice = {
	id: string;
	purpose: 'read' | 'post';
	status: (typeof phases)[number];
};

export type MemberSceneStatus = { pending: MemberSceneChoice | null; postingAvailable?: boolean };

export type MemberDirectory = 'empty' | 'sole' | 'multiple' | 'incomplete';

export type Place = { epoch: number; seq: number };

export type MemberPlace = { place: Place } & (
	| { kind: 'post'; body: string; register: 'in-character' | 'out-of-character' }
	| { kind: 'withheld' }
);

export type MemberScenePage = { title: string; places: MemberPlace[]; next?: Place };

export function decodeMemberSceneStatus({
	pending,
	postingAvailable
}: MemberSceneStatus): MemberSceneStatus | null {
	const available = postingAvailable === true;

	if (pending === null) return { pending, postingAvailable: available };

	if (!pending) return null;

	const { id, purpose, status } = pending;

	if (
		!isOpaqueMemberId(id) ||
		(purpose !== 'read' && purpose !== 'post') ||
		!phases.includes(status)
	)
		return null;

	return { pending: { id, purpose, status }, postingAvailable: available };
}

export function selectMemberRoster(world: string) {
	return procedure<
		{ action: 'selectRoster'; world: string },
		{
			directory: MemberDirectory;
			pending?: MemberSceneChoice;
		}
	>(continuationMethod, { action: 'selectRoster', world });
}

export function changeMemberChoice(
	action: 'consent' | 'cancel' | 'preparePost',
	choice: MemberSceneChoice
) {
	// Echo the phase that the user acted on, not a later status from another tab.
	const { id, purpose, status } = choice;

	return procedure<
		MemberSceneChoice & { action: typeof action },
		MemberSceneStatus & {
			authorizeUrl?: string;
		}
	>(continuationMethod, { action, id, purpose, status });
}

export function startRosterConsent(world: string) {
	return procedure<
		rosterConsent.StartMemberSceneConsentInput,
		rosterConsent.StartMemberSceneConsentOutput
	>(rosterConsent.StartMemberSceneConsentNsid, { world });
}

export function stageMemberScene(world: string, title: string, cast: string[]) {
	return procedure<open.OpenMembersSceneInput, open.OpenMembersSceneOutput>(
		open.OpenMembersSceneNsid,
		{ action: 'stage', world, title, cast }
	);
}

export function openMemberScene(attempt: string) {
	return procedure<
		{ attempt: string },
		{
			opened: true;
			continuation: 'selected' | 'unavailable';
			pending?: MemberSceneChoice;
		}
	>(openMethod, { attempt });
}

export function readMemberScene(id: string, after?: Place) {
	return procedure<{ id: string; after?: Place }, MemberScenePage>(readMethod, { id, after });
}

export function followMemberConsent(authorizeUrl: string | undefined): boolean {
	if (authorizeUrl === undefined) return false;

	const url = new URL(authorizeUrl);

	if (url.protocol !== 'https:' || url.username || url.password)
		throw new Error('Invalid approval URL');
	window.location.assign(url);

	return true;
}
