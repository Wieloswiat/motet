<script lang="ts">
	import { page } from '$app/state';
	import type { at_motet_pilot_querydefs as defs } from '@motet/lexicons';
	import { onMount } from 'svelte';
	import { MediaQuery } from 'svelte/reactivity';
	import {
		getPreferences,
		subscribePreferences,
		type StoredPreferences
	} from '#lib/motet/preferences.js';
	import { createWorldSheet } from '#lib/motet/theme.js';
	import {
		browserWorldReaders,
		forWorld,
		saveWorldReader,
		setWorldReader,
		type WorldReader
	} from '#lib/motet/theme-reader.js';
	import type { LayoutProps } from './$types';

	let { data, children }: LayoutProps = $props();

	// Use the child's public projection, including its resolved DID. A second lookup
	// could already refer to a different World when following a handle.
	const world: defs.World | undefined = $derived(page.data.world);
	let preferences = $state.raw<StoredPreferences>();
	let overrides = $state.raw<typeof data.worldReaders>();
	let unavailable = $state(false);
	let unsaved = $state.raw<{ did: string; value: WorldReader }>();
	const temporary = $derived(unsaved?.did === world?.did ? unsaved?.value : undefined);
	const defaults = $derived(preferences ?? data.reader);

	const current: WorldReader = $derived(
		temporary ?? (overrides ?? data.worldReaders).find(({ did }) => did === world?.did) ?? {}
	);

	const dark = new MediaQuery('(prefers-color-scheme: dark)');
	const contrast = new MediaQuery('(prefers-contrast: more)');
	const worldSheet = createWorldSheet();
	const sheet = $derived(worldSheet(world?.config?.theme, forWorld(defaults, current)));

	setWorldReader({
		get defaults() {
			return defaults;
		},
		get current() {
			return current;
		},
		get issue() {
			if (temporary) return 'Couldn’t save this change. It will last only for this visit.';

			return unavailable ? 'Couldn’t read this browser’s World settings.' : '';
		},
		change(value) {
			if (!world) return;
			const did = world.did;

			try {
				overrides = saveWorldReader(did, value);
				unsaved = undefined;
				unavailable = false;
			} catch {
				unsaved = { did, value };
			}
		}
	});

	onMount(() => {
		try {
			preferences = getPreferences();
			overrides = browserWorldReaders();
		} catch {
			unavailable = true;
		}

		return subscribePreferences((value) => {
			preferences = value;
		});
	});
</script>

<svelte:head>
	<svelte:element this={"style"}>{sheet.css}</svelte:element>
</svelte:head>

<div
	data-live-world
	{...sheet.attrs}
	data-mode={sheet.mode ?? (dark.current ? 'dark' : 'light')}
	data-contrast={defaults.highContrast || contrast.current ? 'high' : 'standard'}
>
	{@render children()}
</div>
