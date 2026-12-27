import { plainText } from '#lib/links/inline.js';

export function displayedProse(body: string): string {
	return plainText(body, true, false);
}

// A reader can see the original text as well as a phrase split by formatting marks.
export function privatePostText(body: string): string {
	const displayed = displayedProse(body);

	return displayed === body ? body : `${displayed}\n${body}`;
}
