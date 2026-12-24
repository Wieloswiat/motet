import type { Attachment } from 'svelte/attachments';
import { loadEngine } from './engine.js';
import { getPreferences, subscribePreferences, toCompileOptions } from './preferences.js';

/** The World whose theme a subtree takes: a demo World's key, or `motet` for Motet's own look. */
export interface WorldRef {
	world: string;
}

/**
 * Applies a World's theme to the element it is attached to, keeping it in step
 * with the reader's saved preferences and disconnecting observers on unmount.
 */
export function world(ref: WorldRef | null): Attachment<HTMLElement> {
	return (element) => {
		// The public World layout already supplies the projected theme and reader settings.
		if (ref === null || element.closest('[data-live-world]')) {
			return;
		}

		let detached = false;
		let handle: ReturnType<Window['Motet']['mountWorld']> | null = null;
		let unsubscribe: (() => void) | null = null;

		const engine =
			ref.world === 'motet'
				? import('@motet/design/engine').then(() => window.Motet)
				: loadEngine();

		void engine.then((motet) => {
			const record =
				ref.world === 'motet' ? motet.defaultRecord : window.MotetDemo.byKey(ref.world)?.record;

			if (!detached && record !== undefined) {
				handle = motet.mountWorld(element, record, toCompileOptions(getPreferences()));
				unsubscribe = subscribePreferences((prefs) => {
					handle?.update(undefined, toCompileOptions(prefs));
				});
			}
		});

		return () => {
			detached = true;
			unsubscribe?.();
			handle?.destroy?.();
		};
	};
}
