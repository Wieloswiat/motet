import {
	at_motet_pilot_memberoverview as overview,
	at_motet_pilot_memberprogress as progress,
	at_motet_pilot_memberscenedirectory as directory,
	at_motet_pilot_resumememberroster as roster
} from '@motet/lexicons';
import { procedure } from '#lib/api.js';
import { isString } from '#lib/text.js';
import { decodeMemberSceneStatus, validDirectoryLabel } from './api.js';
import { decodePlace, laterThan, type JsonValue, type Place } from './page.js';

export type Overview = overview.MemberOverviewOutput;

export type Target = { world: string; id?: never } | { id: string; world?: never };

export type DirectoryPage = { entries: directory.DirectoryEntry[]; cursor?: string; next?: string };

export function hostedWorld(value: unknown): value is string {
	return isString(value) && /^did:plc:[2-7a-z]{24}$/.test(value);
}

export async function resumeRoster(actor: string, attempt: string) {
	const reply = await procedure<roster.ResumeMemberRosterInput, roster.ResumeMemberRosterOutput>(
		roster.ResumeMemberRosterNsid,
		{ actor, attempt },
		AbortSignal.timeout(15_000),
		actor
	);

	if (!hostedWorld(reply.world)) throw new Error('Unconfirmed World');

	return reply.world;
}

export async function readOverview(actor: string, target: Target, signal: AbortSignal) {
	const reply = await procedure<overview.MemberOverviewInput, Overview>(
		overview.MemberOverviewNsid,
		{ actor, ...target },
		AbortSignal.any([signal, AbortSignal.timeout(20_000)]),
		actor
	);

	if (
		reply.actor !== actor ||
		!hostedWorld(reply.world) ||
		(target.world && reply.world !== target.world) ||
		![true, false].includes(reply.archived) ||
		(reply.converted !== undefined && reply.converted !== true) ||
		![true, false].includes(reply.owner) ||
		(reply.duties !== undefined &&
			(!Array.isArray(reply.duties) ||
				new Set(reply.duties).size !== reply.duties.length ||
				reply.duties.some(
					(duty) => !['scenes', 'characters', 'lore', 'moderation'].includes(duty)
				))) ||
		reply.details?.joinPolicy !== 'invite' ||
		!isString(reply.details.displayName) ||
		!reply.details.displayName.trim()
	) {
		throw new Error('Unconfirmed member overview');
	}

	return reply;
}

export async function sceneDirectory(
	actor: string,
	world: string,
	signal: AbortSignal,
	cursor?: string
): Promise<DirectoryPage> {
	const reply = await directoryRequest({ actor, world, action: 'list', cursor }, signal);
	const { choices, cursor: next } = reply;

	if (reply.pending !== undefined) throw new Error('Unexpected scene choice');
	checkDirectoryPage(choices, cursor, next, 16);

	return { entries: choices, cursor, next };
}

export function checkDirectoryPage(
	choices: directory.DirectoryEntry[] | undefined,
	cursor: string | undefined,
	next: string | undefined,
	limit: number
): asserts choices is directory.DirectoryEntry[] {
	if (
		!Array.isArray(choices) ||
		choices.length > limit ||
		(next !== undefined &&
			(!isString(next) || !/^[a-zA-Z0-9_-]{1,512}$/.test(next) || next === cursor)) ||
		new Set(choices.map((entry) => entry.choice)).size !== choices.length ||
		choices.some(
			({ choice, code, label }) =>
				!isString(choice) ||
				!/^[a-f0-9]{64}$/.test(choice) ||
				!isString(code) ||
				!/^[A-F0-9]{10}$/.test(code) ||
				(label !== undefined && (!isString(label) || !validDirectoryLabel(label)))
		)
	) {
		throw new Error('Unconfirmed directory');
	}
}

export async function chooseScene(
	actor: string,
	world: string,
	signal: AbortSignal,
	page: DirectoryPage,
	choice: string
) {
	if (!page.entries.some((entry) => entry.choice === choice)) throw new Error('Missing scene');

	const reply = await directoryRequest(
		{ actor, world, action: 'select', cursor: page.cursor, choice },
		signal
	);

	if (reply.choices !== undefined || reply.cursor !== undefined)
		throw new Error('Unexpected scene list');

	return selectedScene(reply.pending);
}

export function selectedScene(pending: directory.MemberSceneDirectoryOutput['pending']) {
	if (pending?.status !== 'selected' || pending.purpose !== 'read' || !isString(pending.id))
		throw new Error('Unconfirmed scene choice');

	const selected = decodeMemberSceneStatus({
		pending: { id: pending.id, purpose: pending.purpose, status: pending.status }
	})?.pending;

	if (!selected) throw new Error('Missing scene choice');

	return selected;
}

function directoryRequest(input: directory.MemberSceneDirectoryInput, signal: AbortSignal) {
	return procedure<directory.MemberSceneDirectoryInput, directory.MemberSceneDirectoryOutput>(
		directory.MemberSceneDirectoryNsid,
		input,
		AbortSignal.any([signal, AbortSignal.timeout(20_000)]),
		input.actor
	);
}

// A reader page and a progress check both use the same protected refresh slot.
// The UI sequences them; reading never implicitly advances the saved place.
export async function position(actor: string, id: string, place?: Place) {
	const reply = await procedure<progress.MemberProgressInput, { id: string; bookmark?: JsonValue }>(
		progress.MemberProgressNsid,
		{ id, actor, action: place ? 'mark' : 'status', place },
		AbortSignal.timeout(50_000),
		actor
	);

	const current = decodePlace(reply.bookmark);

	if (
		reply.id !== id ||
		(!current && reply.bookmark !== undefined) ||
		(place && (!current || laterThan(place, current)))
	) {
		throw new Error('Unconfirmed reading position');
	}

	return current ?? undefined;
}

// Page cursors are exclusive. Use only a confirmed publication's exact place.
export function before({ epoch, seq }: Place): Place | undefined {
	if (seq > 0) return { epoch, seq: seq - 1 };

	if (epoch > 0) return { epoch: epoch - 1, seq: Number.MAX_SAFE_INTEGER };

	return undefined;
}
