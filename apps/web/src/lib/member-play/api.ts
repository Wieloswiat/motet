import {
	at_motet_pilot_memberscenecontinuation as continuation,
	at_motet_pilot_openmembersscene as open,
	at_motet_pilot_readmemberscene as read,
	at_motet_pilot_startmembersceneconsent as rosterConsent
} from '@motet/lexicons';
import { procedure } from '#lib/api.js';
import { decodeMemberScenePage, type JsonValue, type Place } from './page.js';

export type { MemberPlace, MemberScenePage, Place } from './page.js';

export const memberSceneStatusMethod = 'at.motet.pilot.getMemberSceneContinuation';
const continuationMethod = continuation.MemberSceneContinuationNsid;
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

export type MemberSceneStatus = {
	pending: MemberSceneChoice | null;
	postingAvailable?: boolean;
	tableAvailable?: boolean;
	progressAvailable?: boolean;
	draftAvailable?: boolean;
};

export type HostedWorld = import('@motet/lexicons').at_motet_pilot_play_listmemberworlds.World;

export type MemberDirectory = 'empty' | 'sole' | 'multiple' | 'incomplete';

export function decodeMemberSceneStatus({
	pending,
	postingAvailable,
	tableAvailable,
	progressAvailable,
	draftAvailable
}: MemberSceneStatus): MemberSceneStatus | null {
	const features = {
		postingAvailable: postingAvailable === true,
		...(tableAvailable === true && { tableAvailable: true }),
		...(progressAvailable === true && { progressAvailable: true }),
		...(draftAvailable === true && { draftAvailable: true })
	};

	if (pending === null) return { pending, ...features };

	if (!pending) return null;

	const { id, purpose, status } = pending;

	if (
		!isOpaqueMemberId(id) ||
		(purpose !== 'read' && purpose !== 'post') ||
		!phases.includes(status)
	)
		return null;

	return { pending: { id, purpose, status }, ...features };
}

export type DirectoryEntry = continuation.DirectoryEntry;

export function validDirectoryLabel(label: string): boolean {
	return (
		label.length > 0 &&
		label.length <= 160 &&
		label.trim() === label &&
		Array.from(label).length <= 80 &&
		!/\p{Cc}/u.test(label)
	);
}

export function directoryEntries(entries: DirectoryEntry[]): DirectoryEntry[] {
	if (entries.length > 16) throw new Error('Unconfirmed directory');

	const labels = new Set<string>();
	const choices = new Set<string>();

	return entries.map(({ label, choice }) => {
		if (
			!validDirectoryLabel(label) ||
			!/^[a-f0-9]{64}$/.test(choice) ||
			labels.has(label) ||
			choices.has(choice)
		)
			throw new Error('Unconfirmed label');

		labels.add(label);
		choices.add(choice);

		return { label, choice };
	});
}

export function selectMemberRoster(world: string, choice?: string) {
	return procedure<
		continuation.MemberSceneContinuationInput,
		{
			directory: MemberDirectory;
			pending?: MemberSceneChoice;
			choices?: DirectoryEntry[];
		}
	>(
		continuationMethod,
		choice === undefined
			? { action: 'selectRoster', world }
			: { action: 'selectLabel', world, choice }
	);
}

export function changeMemberChoice(
	action: 'consent' | 'cancel' | 'preparePost',
	choice: MemberSceneChoice,
	actor: string
) {
	// Echo the phase that the user acted on, not a later status from another tab.
	const { id, purpose, status } = choice;

	return procedure<
		MemberSceneChoice & { action: typeof action },
		MemberSceneStatus & {
			authorizeUrl?: string;
		}
	>(continuationMethod, { action, id, purpose, status }, undefined, actor);
}

export function startRosterConsent(world: string) {
	return procedure<
		rosterConsent.StartMemberSceneConsentInput,
		rosterConsent.StartMemberSceneConsentOutput
	>(rosterConsent.StartMemberSceneConsentNsid, { world });
}

export function stageMemberScene(
	actor: string,
	world: string,
	title: string,
	cast: string[],
	directoryLabel?: string,
	memberCharacters?: open.OpenMembersSceneInput['memberCharacters'],
	turnDays?: number
) {
	return procedure<open.OpenMembersSceneInput, open.OpenMembersSceneOutput>(
		open.OpenMembersSceneNsid,
		{ action: 'stage', world, title, cast, directoryLabel, memberCharacters, turnDays },
		undefined,
		actor
	);
}

export type MemberSceneOpening = {
	opened: true;
	continuation: 'selected' | 'unavailable';
	pending?: MemberSceneChoice;
};

export function openMemberScene(actor: string, attempt: string, continuationId?: string) {
	return procedure<{ attempt: string; continuationId?: string }, MemberSceneOpening>(
		openMethod,
		{ attempt, continuationId },
		undefined,
		actor
	);
}

export async function readMemberScene(id: string, after: Place | undefined, actor: string) {
	const reply = await procedure<read.ReadMemberSceneInput, JsonValue>(
		read.ReadMemberSceneNsid,
		{ id, after },
		undefined,
		actor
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
