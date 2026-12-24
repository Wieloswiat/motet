let loading: Promise<Window['Motet']> | undefined;

/**
 * Loads Motet's engine and the demo Worlds in the browser, once.
 *
 * The demo reads `window.Motet` while it loads, so import the engine first.
 */
export function loadEngine(): Promise<Window['Motet']> {
	loading ??= (async () => {
		await import('@motet/design/engine');
		await import('@motet/design/demo');

		return window.Motet;
	})();

	return loading;
}
