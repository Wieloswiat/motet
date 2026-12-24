import type { at_motet_pilot_listcharacters as list } from '@motet/lexicons';
import { isString } from '#lib/text.js';

const endpoint = '/xrpc/at.motet.pilot.getCharacterPortrait?';

export function portraitUrl(author: string, card?: list.Card): string | undefined {
	if (!card?.hasPortrait) return;
	const params = new URLSearchParams({ author, rkey: card.rkey, cid: card.cid });

	return `${endpoint}${params}`;
}

// A same-origin <img> would send a revoked cookie after Sign out everywhere.
export async function fetchPortrait(src: string, signal: AbortSignal): Promise<Blob | undefined> {
	if (!src.startsWith(endpoint)) return;

	try {
		const response = await fetch(src, {
			credentials: 'omit',
			cache: 'no-store',
			redirect: 'error',
			signal
		});

		if (response.ok && response.headers.get('content-type') === 'image/jpeg') {
			return await response.blob();
		}
	} catch {
		// Leave the initials in place if the request fails or the card changes.
	}
}

// 240,000 bytes encoded as padded base64. Only restore JPEG data, never an arbitrary URL.
export function validPortrait(value: unknown): value is string {
	return (
		isString(value) &&
		value.length <= 320_000 &&
		value.length % 4 === 0 &&
		/^\/9j\/[a-zA-Z0-9+/]+={0,2}$/.test(value)
	);
}

export async function makePortrait(file: File): Promise<string> {
	if (
		!['image/jpeg', 'image/png', 'image/webp'].includes(file.type) ||
		file.size > 10 * 1024 * 1024
	) {
		throw new Error('Unsupported portrait');
	}

	// Publish only the visible 3:4 crop, not the original file or its metadata.
	const image = await createImageBitmap(file);

	try {
		const height = Math.min(image.height, (image.width * 4) / 3);
		const width = (height * 3) / 4;
		const canvas = document.createElement('canvas');
		const context = canvas.getContext('2d');

		if (!context) throw new Error('Image conversion unavailable');

		for (const limit of [1024, 768, 512]) {
			canvas.height = Math.min(limit, Math.ceil(height));
			canvas.width = Math.max(1, Math.round((canvas.height * 3) / 4));
			context.fillStyle = 'white';
			context.fillRect(0, 0, canvas.width, canvas.height);
			context.drawImage(
				image,
				(image.width - width) / 2,
				(image.height - height) / 2,
				width,
				height,
				0,
				0,
				canvas.width,
				canvas.height
			);
			const jpeg = canvas.toDataURL('image/jpeg', 0.85).split(',')[1];

			if (validPortrait(jpeg)) return jpeg;
		}

		throw new Error('Portrait too large');
	} finally {
		image.close();
	}
}
