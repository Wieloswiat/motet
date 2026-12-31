import type { at_motet_pilot_querydefs as defs } from '@motet/lexicons';
import { recordObject } from '#lib/moderation/reading.js';
import { byteLength, isString } from '#lib/text.js';

export const maxImages = 4;

// Padded base64 for 240,000 bytes per post image or 96,000 per private portrait.
const sizes = {
	post: { maxEncoded: 320_000, limits: [1024, 768, 512, 384] },
	portrait: { maxEncoded: 128_000, limits: [512, 384, 256] }
};

export function descriptionIssue(text: string): string {
	if (!text.trim()) return 'Describe this image before posting.';

	if (byteLength(text) > 2000) return 'Shorten this description to 2,000 bytes or less.';

	if (text.includes('\0') || !text.isWellFormed()) return 'Remove unsupported characters.';

	return '';
}

// Keep the signed order: filtering out one entry could label the next picture with the wrong text.
export function postDescriptions(value: defs.AdmittedPost['value']): string[] {
	if (!recordObject(value) || !('images' in value)) return [];
	const { images } = value;

	if (!Array.isArray(images) || images.length > maxImages) return [];
	const descriptions = [];

	for (const item of images) {
		if (
			!recordObject(item) ||
			!('alt' in item) ||
			!isString(item.alt) ||
			descriptionIssue(item.alt)
		)
			return [];
		descriptions.push(item.alt);
	}

	return descriptions;
}

// Read the first frame header before asking the browser to allocate decoded pixels.
function jpegSize(data: DataView) {
	if (data.getUint16(0) !== 0xffd8) throw new Error('Expected JPEG');
	let offset = 2;

	while (offset < data.byteLength) {
		if (data.getUint8(offset++) !== 0xff) break;

		while (data.getUint8(offset) === 0xff) offset++;
		const marker = data.getUint8(offset++);
		const length = data.getUint16(offset);

		if (length < 2 || offset + length > data.byteLength) break;

		if (marker === 0xc0 || marker === 0xc1 || marker === 0xc2) {
			return { width: data.getUint16(offset + 5), height: data.getUint16(offset + 3) };
		}

		// Skip only tables, comments and application metadata preceding the first frame.
		if (!(marker >= 0xe0 && marker <= 0xef) && ![0xc4, 0xdb, 0xdd, 0xfe].includes(marker)) break;

		offset += length;
	}

	throw new Error('Missing JPEG frame');
}

function sourceSize(type: string, header: DataView) {
	if (type === 'image/jpeg') return jpegSize(header);

	if (
		type === 'image/png' &&
		header.getUint32(0) === 0x89504e47 &&
		header.getUint32(4) === 0x0d0a1a0a &&
		header.getUint32(12) === 0x49484452
	) {
		return { width: header.getUint32(16), height: header.getUint32(20) };
	}

	throw new Error('Unsupported file');
}

export async function makeImage(
	file: File,
	signal: AbortSignal,
	kind: keyof typeof sizes = 'post'
): Promise<string> {
	if (file.size > 10_000_000) throw new Error('File too large');
	const header = new DataView(await file.slice(0, 512 * 1024).arrayBuffer());
	const { width, height } = sourceSize(file.type, header);

	if (!width || !height || width * height > 16_000_000 || Math.max(width, height) > 8192) {
		throw new Error('Image too large');
	}

	signal.throwIfAborted();
	const bitmap = await createImageBitmap(file);

	try {
		signal.throwIfAborted();

		// Orientation can swap the dimensions. Never copy metadata from the file.
		if (bitmap.width * bitmap.height !== width * height) throw new Error('Unexpected image size');
		const canvas = document.createElement('canvas');
		const context = canvas.getContext('2d');

		if (!context) throw new Error('Canvas unavailable');

		// Keep the full post image. For portraits, send only the visible centre crop.
		const { limits, maxEncoded } = sizes[kind];
		const h = kind === 'portrait' ? Math.min(bitmap.height, (bitmap.width * 4) / 3) : bitmap.height;
		const w = kind === 'portrait' ? (h * 3) / 4 : bitmap.width;

		for (const limit of limits) {
			const scale = Math.min(1, limit / Math.max(w, h));
			canvas.width = Math.max(1, Math.round(w * scale));
			canvas.height = Math.max(1, Math.round(h * scale));
			context.fillStyle = 'white';
			context.fillRect(0, 0, canvas.width, canvas.height);
			context.drawImage(
				bitmap,
				(bitmap.width - w) / 2,
				(bitmap.height - h) / 2,
				w,
				h,
				0,
				0,
				canvas.width,
				canvas.height
			);
			const url = canvas.toDataURL('image/jpeg', 0.85);
			const prefix = 'data:image/jpeg;base64,';

			if (url.startsWith(prefix) && url.length <= maxEncoded + prefix.length)
				return url.slice(prefix.length);
		}

		throw new Error('Could not shrink image');
	} finally {
		bitmap.close();
	}
}

export function imageBlob(jpeg: string, kind: keyof typeof sizes = 'post'): Blob {
	const { maxEncoded, limits } = sizes[kind];

	if (!isString(jpeg) || jpeg.length > maxEncoded || jpeg.length % 4 !== 0)
		throw new Error('Invalid image');
	const data = Uint8Array.from(atob(jpeg), (c) => c.charCodeAt(0));
	const { width, height } = jpegSize(new DataView(data.buffer));

	if (!width || !height || Math.max(width, height) > limits[0])
		throw new Error('Invalid image size');

	return new Blob([data], { type: 'image/jpeg' });
}
