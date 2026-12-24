const encoder = new TextEncoder();
const segments = new Intl.Segmenter(undefined, { granularity: 'grapheme' });

export function byteLength(text: string): number {
	return encoder.encode(text).length;
}

export function nameTooLong(name: string): boolean {
	return byteLength(name) > 640 || [...segments.segment(name)].length > 64;
}
