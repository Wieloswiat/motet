import { byteLength } from '#lib/text.js';

const segments = new Intl.Segmenter(undefined, { granularity: 'grapheme' });

export function noteIssue(note: string) {
	if (byteLength(note) > 1200) return 'Shorten the note to 1,200 bytes.';

	if ([...segments.segment(note)].length > 300) return 'Use up to 300 characters.';

	if (/\p{Cc}/u.test(note.replaceAll(/[\t\r\n]/g, '')))
		return 'Remove control characters from the note.';

	return '';
}

export function localDay(iso?: string) {
	if (!iso) return '';
	const date = new Date(iso);

	return new Date(date.getTime() - date.getTimezoneOffset() * 60_000).toISOString().slice(0, 10);
}

// A note-only edit must not move the return time, even from another time zone.
export function returnTime(day: string, previous?: string, now = Date.now()) {
	if (!day) return undefined;
	const until = previous && day === localDay(previous) ? previous : `${day}T00:00`;
	const time = Date.parse(until);

	if (!Number.isFinite(time) || time <= now || time > now + 365 * 86_400_000) return null;

	if (localDay(until) !== day) return null;

	return until === previous ? previous : new Date(time).toISOString();
}
