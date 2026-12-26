import { at_motet_pilot_getscenecontrols as controls } from '@motet/lexicons';
import { query } from '#lib/api.js';

export type SceneControls = controls.GetSceneControlsOutput;

// Read after navigation, never as part of a public page preload. The host
// rechecks permission when a player actually changes the scene.
export async function sceneControls(actor: string, world: string, signal: AbortSignal) {
	const grants = await query<SceneControls>(
		(input, init) =>
			fetch(input, {
				...init,
				mode: 'same-origin',
				cache: 'no-store',
				redirect: 'error',
				headers: { accept: 'application/json', 'X-Motet-Account': actor },
				signal
			}),
		controls.GetSceneControlsNsid,
		{ world }
	);

	if (
		(grants.setCast !== true && grants.setCast !== false) ||
		(grants.close !== true && grants.close !== false)
	)
		throw new Error('Invalid scene permissions');

	return grants;
}
