import { plainText } from '#lib/links/inline.js';

export function displayedProse(body: string): string {
	return plainText(body, true, false);
}

const graphemes = new Intl.Segmenter();

// Keep the public composer's first line and 160-code-point limit, but don't
// split a combining sequence or a family emoji at the boundary.
export function quotePrefix(text: string): string {
	const source = text.trim();
	let remaining = 160;
	let end = 0;

	for (const { segment } of graphemes.segment(source)) {
		if (/[\r\n\u2028\u2029]/u.test(segment)) break;
		remaining -= [...segment].length;

		if (remaining < 0) break;
		end += segment.length;
	}

	const excerpt = source.slice(0, end);

	if (!/[^\s\p{Default_Ignorable_Code_Point}\p{Cc}\p{M}]/u.test(excerpt)) return '';

	return `“${excerpt}${end < source.length ? '…' : ''}”\n\n`;
}

// A reader can see the original text as well as a phrase split by formatting marks.
export function privatePostText(body: string): string {
	const displayed = displayedProse(body);

	return displayed === body ? body : `${displayed}\n${body}`;
}
