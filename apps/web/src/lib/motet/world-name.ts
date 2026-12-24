import type { at_motet_pilot_querydefs as defs } from '@motet/lexicons';
import { fullHandle } from '#lib/components/players.js';
import { byteLength, isString } from '#lib/text.js';

export function storedWorldDid(value: unknown): value is string {
	return (
		isString(value) &&
		value.length <= 2048 &&
		/^did:[a-z0-9]+:(?:[A-Za-z0-9._:-]|%[0-9A-Fa-f]{2})+$/.test(value) &&
		!value.endsWith(':')
	);
}

// AT Protocol uses the same sentinel for every unresolved handle.
export function validWorldHandle(value: unknown): value is string {
	return isString(value) && value.toLowerCase() !== 'handle.invalid' && fullHandle(value);
}

export function worldHandle(world: defs.World): string | undefined {
	const handle = world.handle?.trim();

	return validWorldHandle(handle) ? handle : undefined;
}

export function worldName(world: defs.World): string | undefined {
	// A direct lookup can return a name too long for the public directory.
	const name = world.displayName;

	if (name && name.length <= 640 && byteLength(name) <= 640 && name.trim()) return name.trim();

	return worldHandle(world);
}

export function worldLabel(world: defs.World): string {
	return worldName(world) ?? `World …${world.did.slice(-6)}`;
}
