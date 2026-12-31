import { decodeRoll, type RollResult } from '../components/dice.js';
import { validRole, type MemberRole } from './characters.js';
import { nameTooLong } from '../text.js';
import { playerDid } from '../components/players.js';

const maxScenePlaces = 16;
const maxTitleBytes = 1200;
const maxBodyBytes = 65_536;
const utf8 = new TextEncoder();
const timestamp = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2})$/;

type JsonObject = { [name: string]: JsonValue | undefined };

export type JsonValue = null | boolean | number | string | JsonObject | JsonValue[];

export type Place = { epoch: number; seq: number };

export type MemberPlace = { place: Place } & (
	| {
			kind: 'post';
			body: string;
			register: 'in-character' | 'out-of-character';
			author: string;
			memberCharacter?: string;
			npcName?: string;
			npcAuthor?: string;
			answeredRoll?: true;
			createdAt?: string;
			roll?: RollResult;
	  }
	| { kind: 'withheld' }
);

export type MemberScenePage = {
	title: string;
	archived?: true;
	closed?: true;
	memberHistory?: MemberRole[];
	memberRoles?: MemberRole[];
	places: MemberPlace[];
	next?: Place;
};

function isObject(value: JsonValue | undefined): value is JsonObject {
	return value !== null && value !== undefined && Object.getPrototypeOf(value) === Object.prototype;
}

function hasFields(value: JsonObject, fields: readonly string[]): boolean {
	return (
		Object.keys(value).length === fields.length &&
		fields.every((field) => Object.hasOwn(value, field))
	);
}

function isText(value: JsonValue | undefined): value is string {
	return Object.prototype.toString.call(value) === '[object String]';
}

function boundedText(value: JsonValue | undefined, maximum: number): value is string {
	return isText(value) && value.length <= maximum && utf8.encode(value).byteLength <= maximum;
}

function isSafeInteger(value: JsonValue | undefined): value is number {
	return Number.isSafeInteger(value);
}

export function decodePlace(value: JsonValue | undefined): Place | null {
	if (!isObject(value) || !hasFields(value, ['epoch', 'seq'])) return null;

	const { epoch, seq } = value;

	if (!isSafeInteger(epoch) || epoch < 0 || epoch > 0xffff_ffff || !isSafeInteger(seq) || seq < 0)
		return null;

	return { epoch, seq };
}

function decodeRoles(value: JsonValue | undefined): MemberRole[] | null {
	if (!Array.isArray(value) || value.length > 100) return null;
	const roles: MemberRole[] = [];
	const ids = new Set<string>();

	for (const role of value) {
		if (
			!isObject(role) ||
			!hasFields(role, ['id', 'author', 'name']) ||
			!validRole(role) ||
			ids.has(role.id)
		)
			return null;
		ids.add(role.id);
		roles.push(role);
	}

	return roles;
}

function decodeMemberPlace(
	value: JsonValue,
	roles: MemberRole[],
	edited: boolean
): MemberPlace | null {
	if (!isObject(value)) return null;

	const place = decodePlace(value.place);

	if (!place) return null;

	if (value.kind === 'withheld')
		return hasFields(value, ['kind', 'place']) ? { kind: 'withheld', place } : null;

	const { kind, register, body, author, createdAt, memberCharacter, npcName, npcAuthor } = value;
	const fields = ['kind', 'place', 'body', 'register', 'author'];
	let roll: RollResult | undefined;

	if (Object.hasOwn(value, 'npcName')) {
		if (
			register !== 'in-character' ||
			!isText(npcAuthor) ||
			!playerDid(npcAuthor) ||
			!isText(npcName) ||
			!npcName.trim() ||
			nameTooLong(npcName) ||
			/\p{Cc}/u.test(npcName)
		)
			return null;
		fields.push('npcName', 'npcAuthor');
	} else if (Object.hasOwn(value, 'memberCharacter')) {
		if (
			register !== 'in-character' ||
			!roles.some((role) => role.id === memberCharacter && role.author === author)
		)
			return null;
		fields.push('memberCharacter');
	} else if (
		!edited &&
		register === 'in-character' &&
		roles.some((role) => role.author === author)
	) {
		return null;
	}

	if (Object.hasOwn(value, 'roll')) {
		if (!isObject(value.roll)) return null;
		const result = decodeRoll(value.roll);

		if (!result) return null;
		roll = result;
		fields.push('roll');

		if (value.answeredRoll === true) fields.push('answeredRoll');
	}

	if (Object.hasOwn(value, 'createdAt')) {
		if (
			!boundedText(createdAt, 64) ||
			!timestamp.test(createdAt) ||
			!Number.isFinite(Date.parse(createdAt))
		)
			return null;
		fields.push('createdAt');
	}

	if (
		kind !== 'post' ||
		!hasFields(value, fields) ||
		!isText(author) ||
		!playerDid(author) ||
		(register !== 'in-character' && register !== 'out-of-character') ||
		!boundedText(body, maxBodyBytes)
	)
		return null;

	const post: MemberPlace = { kind, place, register, body, author };

	if (isText(createdAt)) post.createdAt = createdAt;

	if (isText(memberCharacter)) post.memberCharacter = memberCharacter;

	if (isText(npcName) && isText(npcAuthor)) {
		post.npcName = npcName;
		post.npcAuthor = npcAuthor;
	}

	if (roll) post.roll = roll;

	if (value.answeredRoll === true) post.answeredRoll = true;

	return post;
}

export function laterThan(place: Place, previous: Place): boolean {
	return (
		place.epoch > previous.epoch || (place.epoch === previous.epoch && place.seq > previous.seq)
	);
}

/** An invalid response must not leave a partly rendered private page. */
export function decodeMemberScenePage(value: JsonValue, after?: Place): MemberScenePage | null {
	if (!isObject(value)) return null;

	const hasNext = Object.hasOwn(value, 'next');
	const fields = ['title', 'places'];

	const hasRoles = Object.hasOwn(value, 'memberRoles');
	const roles = hasRoles ? decodeRoles(value.memberRoles) : [];

	if (!roles) return null;

	if (hasRoles) fields.push('memberRoles');

	// A narrator may have received a role later. Former roles are bylines, not assignments.
	const edited = Object.hasOwn(value, 'memberHistory');
	const history = edited ? decodeRoles(value.memberHistory) : [];

	if (!history || history.length > maxScenePlaces) return null;
	const speakers = edited ? roles.concat(history) : roles;

	if (speakers.length > 100 || new Set(speakers.map((role) => role.id)).size !== speakers.length)
		return null;

	if (edited) fields.push('memberHistory');

	if (value.closed === true) fields.push('closed');

	if (hasNext) fields.push('next');

	if (value.archived === true) fields.push('archived');

	if (
		!hasFields(value, fields) ||
		!boundedText(value.title, maxTitleBytes) ||
		!Array.isArray(value.places) ||
		value.places.length > maxScenePlaces
	)
		return null;

	const places: MemberPlace[] = [];
	let previous = after;

	for (const raw of value.places) {
		const entry = decodeMemberPlace(raw, speakers, edited);

		if (!entry || (previous && !laterThan(entry.place, previous))) return null;

		places.push(entry);
		previous = entry.place;
	}

	const page: MemberScenePage = { title: value.title, places };

	if (hasRoles) page.memberRoles = roles;

	if (value.closed === true) page.closed = true;

	if (edited) {
		const named = new Set(
			places.flatMap((entry) =>
				entry.kind === 'post' && entry.memberCharacter ? [entry.memberCharacter] : []
			)
		);

		if (history.some((role) => !named.has(role.id))) return null;
		page.memberHistory = history;
	}

	if (value.archived === true) page.archived = true;

	if (!hasNext) return page;

	const next = decodePlace(value.next);
	const last = places.at(-1)?.place;

	if (!next || !last || next.epoch !== last.epoch || next.seq !== last.seq) return null;

	page.next = next;

	return page;
}
