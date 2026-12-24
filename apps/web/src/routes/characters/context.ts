import { resolve } from '$app/paths';
import { playerDid } from '#lib/components/players.js';
import { isSceneKey } from '../w/[world]/play/records.js';

export interface CharacterContext {
	world: string;
	scene?: string;
}

// A scene or World can be a navigation hint, never a caller-provided return URL.
export function characterContext(
	world: string | null,
	scene: string | null
): CharacterContext | undefined {
	if (!world || !playerDid(world)) return;

	return { world, scene: scene && isSceneKey(scene) ? scene : undefined };
}

export function ownerSheet(author: string, rkey: string, context?: CharacterContext) {
	const params = new URLSearchParams({ author });

	if (context) params.set('world', context.world);

	if (context?.scene) params.set('scene', context.scene);

	return resolve(`/characters/[rkey]?${params}`, { rkey });
}
