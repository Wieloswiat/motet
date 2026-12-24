import { worldHandle } from './handle.js';

export type PublicWorld = { did: string; handle: string };

// Only the latest public identity is a shortcut. Keep each outstanding
// public key fingerprint independently until its own file has been checked.
export function rememberWorld(actor: string, { did, handle }: PublicWorld): boolean {
	try {
		localStorage.setItem(`motet.created.v1:${actor}`, `${did} ${handle}`);

		return true;
	} catch {
		return false;
	}
}

export function lastWorld(actor: string): PublicWorld | null {
	try {
		const [did, handle] = localStorage.getItem(`motet.created.v1:${actor}`)?.split(' ') ?? [];

		if (did && /^did:plc:[2-7a-z]{24}$/.test(did) && handle && worldHandle(handle, null) === handle)
			return { did, handle };
	} catch {
		// Setup still works without local storage.
	}

	return null;
}

function pendingKey(actor: string, world: string): string {
	return `motet.pendingBackup.v1:${actor}:${world}`;
}

export function pendingRotation(actor: string, world: string): string | null {
	try {
		const rotation = localStorage.getItem(pendingKey(actor, world));

		return rotation && /^did:key:z[1-9A-HJ-NP-Za-km-z]{48}$/.test(rotation) ? rotation : null;
	} catch {
		return null;
	}
}

export function trackDownload(actor: string, world: string, publicKey: string): boolean {
	try {
		localStorage.setItem(pendingKey(actor, world), publicKey);

		return true;
	} catch {
		return false;
	}
}

export function forgetDownload(actor: string, world: string): void {
	try {
		localStorage.removeItem(pendingKey(actor, world));
	} catch {
		// The reminder may reappear, but verification already succeeded.
	}
}
