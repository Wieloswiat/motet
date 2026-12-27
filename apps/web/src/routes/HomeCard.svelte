<script module lang="ts">
	import { createContext, onMount } from 'svelte';
	import { MediaQuery } from 'svelte/reactivity';
	import { browserWorldReaders, forWorld } from '#lib/motet/theme-reader.js';
	import { themeMedia } from '#lib/motet/theme.js';
	import {
		getPreferences,
		subscribePreferences,
		type StoredPreferences
	} from '#lib/motet/preferences.js';
	import type { CompileOptions, Mode } from '@motet/design/engine';

	const [getCardReaders, provideCardReaders, hasCardReaders] =
		createContext<ReturnType<typeof cardReaders>>();

	// All shelves share one cookie read and one subscription for this visit to Home.
	function cardReaders(initial?: typeof browserWorldReaders) {
		let local = $state.raw<StoredPreferences>();
		let overrides = $state.raw<ReturnType<typeof browserWorldReaders>>();

		onMount(() => {
			function refresh() {
				try {
					local = getPreferences();
					overrides = browserWorldReaders();
				} catch {
					// If cookies are blocked, keep the last known settings or the server's first paint.
				}
			}

			function restore(event: PageTransitionEvent) {
				if (event.persisted) refresh();
			}

			refresh();

			const unsubscribe = subscribePreferences((value) => {
				local = value;
			});

			document.addEventListener('visibilitychange', refresh);
			window.addEventListener('pageshow', restore);

			return () => {
				unsubscribe();
				document.removeEventListener('visibilitychange', refresh);
				window.removeEventListener('pageshow', restore);
			};
		});

		return {
			dark: new MediaQuery('(prefers-color-scheme: dark)'),
			contrast: new MediaQuery('(prefers-contrast: more)'),
			media: themeMedia(),
			get defaults() {
				return local;
			},
			get overrides() {
				return overrides ?? initial?.() ?? [];
			}
		};
	}

	export function setCardReaders(initial: typeof browserWorldReaders) {
		provideCardReaders(cardReaders(initial));
	}

	export function cardMode(
		mode: CompileOptions['mode'],
		worldMode: Mode | undefined,
		systemDark: boolean
	): Mode {
		const system = systemDark ? 'dark' : 'light';

		if (mode === 'world') return worldMode ?? system;

		return mode ?? system;
	}

	export function sceneRoute(did: string, key: string, place?: { epoch: number; seq: number }) {
		const target = { world: encodeURIComponent(did), scene: encodeURIComponent(key) };

		return place
			? ([`/w/[world]/play/[scene]?from=${place.epoch}:${place.seq}`, target] as const)
			: (['/w/[world]/play/[scene]', target] as const);
	}
</script>

<script lang="ts">
	import { resolve } from '$app/paths';
	import type { HostedWorld } from '#lib/member-play/api.js';
	import { membershipRoles } from '#lib/member-play/MemberWorlds.svelte';
	import { worldPitch } from '#lib/world-management/recruiting.js';
	import type { Snippet } from 'svelte';
	import { compileWorld } from '@motet/design/engine';
	import type { at_motet_pilot_querydefs as defs } from '@motet/lexicons';
	import { languages } from '#lib/components/motet/LanguagePicker.svelte';
	import { worldHandle, worldLabel, worldName } from '#lib/motet/world-name.js';
	import { declarations, rememberTheme, themeRecord } from '#lib/motet/theme.js';
	import { DEFAULT_PREFERENCES, toCompileOptions } from '#lib/motet/preferences.js';

	let {
		entry,
		reader = DEFAULT_PREFERENCES,
		note,
		membership,
		onprivate,
		scene,
		children
	}: {
		entry: defs.World;
		reader?: StoredPreferences;
		note?: string;
		membership?: HostedWorld;
		onprivate?: (world: string) => void;
		scene?: { key: string; place?: defs.Place };
		children?: Snippet;
	} = $props();

	const readers = hasCardReaders() ? getCardReaders() : cardReaders();
	const compile = rememberTheme(compileWorld, readers.media);

	const prefs = $derived(
		forWorld(
			readers.defaults ?? reader,
			readers.overrides.find(({ did }) => did === entry.did) ?? {}
		)
	);

	const config = $derived(membership?.membersOnly ? undefined : entry.config);

	const theme = $derived.by(() => {
		if (!config?.theme || prefs.plain) return;
		const record = themeRecord(config.theme);
		const options = toCompileOptions(prefs);

		return compile(record, {
			...options,
			mode: cardMode(options.mode, record.palette.mode, readers.dark.current),
			contrast: readers.contrast.current ? 'high' : options.contrast
		});
	});

	const role = $derived(membership && membershipRoles.get(membership.status));
	const membersOnly = $derived(membership?.membersOnly);
	const personal = $derived(!!note || !!membership);
	const name = $derived(membersOnly ? (worldName(entry) ?? 'Private World') : worldLabel(entry));
	const handle = $derived(worldHandle(entry));

	const href = $derived.by(() => {
		if (membersOnly) return resolve('/play/continue');

		if (scene) return resolve(...sceneRoute(entry.did, scene.key, scene.place));
		const world = encodeURIComponent(entry.did);

		return membership?.status === 'invited'
			? resolve('/w/[world]/members', { world })
			: resolve('/w/[world]', { world });
	});

	function openPrivate(event: MouseEvent) {
		if (
			!membership?.membersOnly ||
			!onprivate ||
			!event.isTrusted ||
			event.defaultPrevented ||
			event.button !== 0 ||
			event.ctrlKey ||
			event.metaKey ||
			event.shiftKey ||
			event.altKey
		)
			return;

		event.preventDefault();
		onprivate(membership.did);
	}

	const language = $derived(config?.language);

	const about = $derived(
		[
			...new Set(
				[
					config?.genre,
					...(config?.tags ?? []),
					languages.find((l) => l.code === language)?.name ?? language,
					config?.pace
				].filter(Boolean)
			)
		].join(', ')
	);

	const pitch = $derived(worldPitch(entry));

	const hue = $derived.by(() => {
		let value = 0;

		for (const letter of entry.did) value = (value * 31 + letter.charCodeAt(0)) % 360;

		return value;
	});
</script>

<a
	{href}
	onclick={membersOnly ? openPrivate : undefined}
	rel={membersOnly ? 'noreferrer' : undefined}
	data-sveltekit-preload-code={membersOnly ? 'off' : undefined}
	data-sveltekit-reload={membersOnly ? '' : undefined}
	data-sveltekit-preload-data={membership || scene ? 'false' : undefined}
	class:personal
	class:feature={!!scene}
	class:themed={!!theme}
	{...theme?.attrs}
	style={theme ? declarations(theme.vars) : undefined}
	style:--avatar-hue={hue}
>
	{#if !prefs.plain && prefs.decoration !== 'off'}
		<span class="cover" data-preset={config?.theme?.preset} aria-hidden="true"></span>
	{/if}
	{#if children}
		{@render children()}
	{:else}
		<span class="head">
			<span class="m-avatar m-avatar--kind_world m-avatar--size_md" aria-hidden="true">
				{#if membersOnly}<span class="m-icon">lock</span>
				{:else if worldName(entry)}{name.match(/^./u)?.[0].toUpperCase()}{:else}<span class="m-icon"
						>public</span
					>{/if}
			</span>
			<span class="identity"
				><bdi class="name">{name}</bdi>
				{#if name !== handle && (!membersOnly || handle)}<bdi class="address"
						>{handle ? `@${handle}` : entry.did}</bdi
					>{/if}
				{#if role}
					<span class="role" class:invited={membership?.status === 'invited'}>
						<span class="m-icon m-icon--sm" aria-hidden="true">{role.icon}</span>
						{membersOnly ? 'Members only' : 'Public'} · {role.label}
					</span>
				{/if}
				{#if config?.archived}<span class="role"
						><span class="m-icon m-icon--sm" aria-hidden="true">archive</span>Archived</span
					>{/if}
			</span>
		</span>
		{#if !personal && pitch}<span class="pitch" dir="auto" lang={language}>{pitch}</span>{/if}
		{#if note}<span class="meta"
				><span class="m-icon m-icon--sm" aria-hidden="true"
					>{note === 'Watching' ? 'visibility' : 'person'}</span
				>{note}</span
			>
		{:else if !personal && about}<bdi class="meta">{about}</bdi>{/if}
	{/if}
</a>

<style>
	a {
		display: flex;
		flex-direction: column;
		min-width: 0;
		overflow: hidden;
		overflow-wrap: anywhere;
		color: var(--ink);
		text-decoration: none;
		background-color: var(--surface);
		background-image: var(--grain);
		border: var(--border-width, 1px) solid var(--frame-line, var(--line));
		border-radius: var(--frame-radius, var(--radius-lg));
		corner-shape: var(--frame-shape, var(--corner-shape));
		box-shadow: var(--elevation-1), var(--edge-light);
		transition: box-shadow var(--dur-effects-fast) var(--ease-effects-fast);
	}
	a:hover {
		box-shadow: var(--elevation-3), var(--edge-light);
	}
	a:focus-visible {
		outline: 2px solid var(--focus);
		outline-offset: 2px;
	}
	.cover {
		--sky: oklch(70% 0.1 var(--avatar-hue));
		height: 112px;
		position: relative;
		overflow: hidden;
		background:
			radial-gradient(
				circle at 73% 42%,
				color-mix(in srgb, white 80%, var(--sky)) 0 16px,
				transparent 17px
			),
			linear-gradient(175deg, var(--sky), var(--ornament-soft));
	}
	.themed .cover {
		--sky: var(--accent);
	}
	.cover::before,
	.cover::after {
		content: '';
		position: absolute;
		inset: 0;
		background: color-mix(in srgb, var(--ornament), var(--sky));
		clip-path: polygon(
			0 42%,
			11% 29%,
			15% 50%,
			26% 36%,
			38% 55%,
			56% 43%,
			68% 63%,
			82% 55%,
			94% 19%,
			100% 34%,
			100% 100%,
			0 100%
		);
	}
	.cover::after {
		transform: scale(-1, 0.65);
		transform-origin: bottom;
		background: color-mix(in srgb, var(--ink) 55%, var(--sky));
	}
	.cover[data-preset='vellum'] {
		--sky: var(--ornament-soft);
		background:
			radial-gradient(ellipse at 38% 4%, #fff5 0 17%, transparent 18%),
			linear-gradient(180deg, var(--ornament-soft), var(--accent-soft));
	}
	.cover[data-preset='vellum']::before {
		background: color-mix(in srgb, var(--accent), var(--accent-soft));
	}
	.cover:is([data-preset='neon'], [data-preset='kepler'], [data-preset='hollow']) {
		background:
			radial-gradient(circle at 79% 15%, #fffc 0 11px, transparent 12px),
			linear-gradient(165deg, var(--surface) 20%, var(--ornament-soft));
	}
	.cover:is([data-preset='kepler'], [data-preset='ledger'])::before,
	.cover:is([data-preset='kepler'], [data-preset='ledger'])::after {
		clip-path: none;
		transform: none;
	}
	.cover[data-preset='kepler']::before {
		background:
			radial-gradient(#fff9 0.7px, transparent 1px) 0 0/47px 31px,
			radial-gradient(#fff4 0.6px, transparent 1px) 2px 6px/31px 17px;
	}
	.cover[data-preset='kepler']::after {
		inset: 37% -8% -190% 15%;
		border: 1px solid var(--accent);
		border-radius: 50%;
		background: radial-gradient(ellipse at 25% 0%, var(--ornament), var(--surface) 42%);
	}
	.cover[data-preset='ledger']::before {
		background:
			repeating-radial-gradient(
				ellipse at 66% 40%,
				transparent 0 9px,
				#ffffff26 10px 11px,
				transparent 12px 22px
			),
			var(--accent);
	}
	.cover[data-preset='ledger']::after {
		background:
			linear-gradient(90deg, #fff2 1px, transparent 1px),
			linear-gradient(#fff2 1px, transparent 1px);
		background-size: 24px 24px;
	}
	.cover:is([data-preset='neon'], [data-preset='ashfall'])::after {
		transform: none;
		clip-path: polygon(
			0 60%,
			8% 60%,
			8% 35%,
			15% 35%,
			15% 70%,
			23% 70%,
			23% 18%,
			28% 18%,
			28% 34%,
			34% 34%,
			34% 63%,
			45% 63%,
			45% 23%,
			54% 23%,
			54% 60%,
			68% 60%,
			68% 38%,
			72% 38%,
			72% 74%,
			81% 74%,
			81% 54%,
			89% 54%,
			89% 42%,
			100% 42%,
			100% 100%,
			0 100%
		);
		background:
			radial-gradient(var(--sky) 0.8px, transparent 1px) 0 0/8px 13px,
			var(--surface);
	}
	.feature:not(:has(.cover)) {
		padding-block-start: 24px;
	}
	.personal .cover {
		height: 84px;
	}
	.feature .cover {
		height: 132px;
		mask-image: linear-gradient(#000 55%, transparent);
	}
	.head {
		display: flex;
		align-items: flex-start;
		gap: 12px;
		padding: 16px 16px 0;
	}
	.cover + .head {
		padding-top: 0;
	}
	.cover + .head .m-avatar {
		margin-top: -18px;
		position: relative;
		box-shadow: 0 0 0 3px var(--surface);
	}
	.identity {
		display: grid;
		min-width: 0;
		gap: 2px;
		padding: 8px 0 12px;
	}
	.name {
		font: var(--display-weight, 600) calc(21px * var(--display-adjust, 1))/1.15 var(--font-display);
		font-variation-settings: var(--display-axes);
		text-transform: var(--display-case);
		letter-spacing: var(--display-tracking);
	}
	.personal .name {
		font-size: calc(19px * var(--display-adjust, 1));
	}
	.address,
	.role,
	.meta {
		font: 400 13px/18px var(--font-ui);
		color: var(--ink-muted);
	}
	.invited {
		font-weight: 600;
		color: var(--ink);
	}
	.pitch,
	.meta {
		padding: 0 16px;
		display: -webkit-box;
		overflow: hidden;
		-webkit-box-orient: vertical;
		-webkit-line-clamp: 3;
		line-clamp: 3;
	}
	.pitch {
		font: 400 calc(15.5px * var(--text-scale, 1))/1.5 var(--font-reading);
		text-wrap: pretty;
		margin-bottom: 12px;
	}
	.meta {
		margin-top: auto;
		margin-bottom: 16px;
		-webkit-line-clamp: 2;
		line-clamp: 2;
	}
	.role,
	.personal .meta {
		display: flex;
		align-items: center;
		gap: 6px;
	}
	@media (max-width: 760px) {
		.feature .cover {
			height: 112px;
		}
	}
</style>
