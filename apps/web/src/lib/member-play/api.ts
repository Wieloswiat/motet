import {
	at_motet_pilot_openmembersscene as open,
	at_motet_pilot_readmemberscene as read,
	at_motet_pilot_startmembersceneconsent as rosterConsent
} from '@motet/lexicons';
import { procedure } from '#lib/api.js';
import { decodeMemberScenePage, type JsonValue, type Place } from './page.js';

export type { MemberPlace, MemberScenePage, Place } from './page.js';

export const memberSceneStatusMethod = 'at.motet.pilot.getMemberSceneContinuation';
const continuationMethod = 'at.motet.pilot.memberSceneContinuation';
const openMethod = 'at.motet.pilot.openAndSelectMemberScene';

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

export async function readMemberScene(id: string, after?: Place) {
	const reply = await procedure<{ id: string; after?: Place }, JsonValue>(
		read.ReadMemberSceneNsid,
		{
			id,
			after
		}
	);

	const page = decodeMemberScenePage(reply, after);

	if (!page) throw new Error('Invalid member scene page');

	return page;
}

export function followMemberConsent(authorizeUrl: string | undefined): boolean {
	if (authorizeUrl === undefined) return false;

	const url = new URL(authorizeUrl);

	if (url.protocol !== 'https:' || url.username || url.password)
		throw new Error('Invalid approval URL');
	window.location.assign(url);

	return true;
}
