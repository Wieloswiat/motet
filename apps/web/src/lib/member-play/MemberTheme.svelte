<script lang="ts">
	import type { Snippet } from 'svelte';
	import { onMount } from 'svelte';
	import { MediaQuery } from 'svelte/reactivity';
	import { createWorldSheet } from '#lib/motet/theme.js';
	import {
		DEFAULT_PREFERENCES,
		getPreferences,
		subscribePreferences
	} from '#lib/motet/preferences.js';
	import type { Overview } from './table.js';

	let { details, children }: { details?: Overview['details']; children: Snippet } = $props();
	let reader = $state.raw(DEFAULT_PREFERENCES);
	const dark = new MediaQuery('(prefers-color-scheme: dark)');
	const contrast = new MediaQuery('(prefers-contrast: more)');
	const worldSheet = createWorldSheet();
	const sheet = $derived(worldSheet(details?.config?.theme, reader));

	// Only the reader's global preferences may leave this tab. The public World
	// layout also saves a per-World cookie, which would expose this membership.
	onMount(() => {
		try {
			reader = getPreferences();
		} catch {
			// A blocked cookie must not prevent reading a scene.
			reader = DEFAULT_PREFERENCES;
		}

		return subscribePreferences((value) => {
			reader = value;
		});
	});
</script>

<svelte:head><svelte:element this={"style"}>{sheet.css}</svelte:element></svelte:head>

<div
	data-live-world
	{...sheet.attrs}
	data-mode={sheet.mode ?? (dark.current ? 'dark' : 'light')}
	data-contrast={reader.highContrast || contrast.current ? 'high' : 'standard'}
>
	<div class="m-world__root">{@render children()}</div>
</div>
