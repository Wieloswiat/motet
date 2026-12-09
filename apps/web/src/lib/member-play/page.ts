const maxScenePlaces = 16;
const maxTitleBytes = 1200;
const maxBodyBytes = 65_536;
const utf8 = new TextEncoder();

type JsonObject = { [name: string]: JsonValue | undefined };

export type JsonValue = null | boolean | number | string | JsonObject | JsonValue[];

export type Place = { epoch: number; seq: number };

export type MemberPlace = { place: Place } & (
	| { kind: 'post'; body: string; register: 'in-character' | 'out-of-character' }
	| { kind: 'withheld' }
);

export type MemberScenePage = { title: string; places: MemberPlace[]; next?: Place };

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

function decodePlace(value: JsonValue | undefined): Place | null {
	if (!isObject(value) || !hasFields(value, ['epoch', 'seq'])) return null;

	const { epoch, seq } = value;

	if (!isSafeInteger(epoch) || epoch < 0 || epoch > 0xffff_ffff || !isSafeInteger(seq) || seq < 0)
		return null;

	return { epoch, seq };
}

function decodeMemberPlace(value: JsonValue): MemberPlace | null {
	if (!isObject(value)) return null;

	const place = decodePlace(value.place);

	if (!place) return null;

	if (value.kind === 'withheld')
		return hasFields(value, ['kind', 'place']) ? { kind: 'withheld', place } : null;

	const { kind, register, body } = value;

	if (
		kind !== 'post' ||
		!hasFields(value, ['kind', 'place', 'body', 'register']) ||
		(register !== 'in-character' && register !== 'out-of-character') ||
		!boundedText(body, maxBodyBytes)
	)
		return null;

	return { kind, place, register, body };
}

function laterThan(place: Place, previous: Place): boolean {
	return (
		place.epoch > previous.epoch || (place.epoch === previous.epoch && place.seq > previous.seq)
	);
}

/** An invalid response must not leave a partly rendered private page. */
export function decodeMemberScenePage(value: JsonValue, after?: Place): MemberScenePage | null {
	if (!isObject(value)) return null;

	const hasNext = Object.hasOwn(value, 'next');

	if (
		!hasFields(value, hasNext ? ['title', 'places', 'next'] : ['title', 'places']) ||
		!boundedText(value.title, maxTitleBytes) ||
		!Array.isArray(value.places) ||
		value.places.length > maxScenePlaces
	)
		return null;

	const places: MemberPlace[] = [];
	let previous = after;

	for (const raw of value.places) {
		const entry = decodeMemberPlace(raw);

		if (!entry || (previous && !laterThan(entry.place, previous))) return null;

		places.push(entry);
		previous = entry.place;
	}

	if (!hasNext) return { title: value.title, places };

	const next = decodePlace(value.next);
	const last = places.at(-1)?.place;

	if (!next || !last || next.epoch !== last.epoch || next.seq !== last.seq) return null;

	return { title: value.title, places, next };
}
