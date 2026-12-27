<script lang="ts">
	import { compileWorld, type Compiled } from '@motet/design/engine';
	import type {
		at_motet_pilot_themehistory as versions,
		at_motet_pilot_worlddefs as defs
	} from '@motet/lexicons';
	import { onMount, untrack } from 'svelte';
	import { MediaQuery } from 'svelte/reactivity';
	import ThemeCreator from './ThemeCreator.svelte';
	import ThemeHistory from './ThemeHistory.svelte';
	import ThemeLibrary from './ThemeLibrary.svelte';
	import LocalChoice from '#lib/components/LocalChoice.svelte';
	import {
		DEFAULT_PREFERENCES,
		getPreferences,
		subscribePreferences,
		toCompileOptions
	} from '#lib/motet/preferences.js';
	import {
		choices,
		chooseTheme,
		declarations,
		sameTheme,
		starts,
		themeLabel,
		themeRecord
	} from '#lib/motet/theme.js';

	let {
		theme = $bindable(),
		creatorDirty = $bindable(false),
		creatorDraft = $bindable(),
		name,
		description,
		history,
		actor
	}: {
		theme: defs.Theme | undefined;
		creatorDirty?: boolean;
		creatorDraft?: defs.Theme;
		name?: string;
		description?: string;
		history?: versions.ThemeHistoryInput;
		actor?: string;
	} = $props();

	const id = $props.id();

	const fields = [
		['mode', 'World’s preferred mode'],
		['display', 'Title face'],
		['reading', 'Reading face'],
		['paragraphs', 'Paragraphs'],
		['density', 'Density'],
		['corner', 'Corners'],
		['ornament', 'Ornament'],
		['finish', 'Finish']
	] as const;

	const titles = new Map([
		['motet', 'IBM Plex Sans'],
		['motet-condensed', 'IBM Plex Sans Condensed'],
		['source-serif', 'Source Serif'],
		['cormorant', 'Cormorant Garamond'],
		['oxanium', 'Oxanium'],
		['grenze-gotisch', 'Grenze Gotisch'],
		['big-shoulders-stencil', 'Big Shoulders Stencil'],
		['archivo', 'Archivo'],
		['mono', 'IBM Plex Mono']
	]);

	const modes = [
		['world', 'World'],
		['light', 'Light'],
		['dark', 'Dark']
	] as const;

	let mode = $state<'world' | 'light' | 'dark'>('world');
	let reader = $state.raw(import.meta.env.SSR ? DEFAULT_PREFERENCES : getPreferences());
	let creator = $state<ThemeCreator>();
	let editing = $state(untrack(() => !!creatorDraft));
	const dark = new MediaQuery('(prefers-color-scheme: dark)');
	const more = new MediaQuery('(prefers-contrast: more)');
	const record = $derived(themeRecord(theme));

	const resolved = $derived({
		mode: record.palette.mode ?? '',
		display: record.type?.display,
		reading: record.type?.reading,
		paragraphs: record.type?.paragraphs ?? 'spaced',
		density: record.density,
		corner: record.shape?.corner,
		ornament: record.ornament?.level ? record.ornament.set : 'none',
		finish: record.material?.finish
	});

	function compile(draft: ReturnType<typeof themeRecord>, previewMode: typeof mode) {
		return compileWorld(draft, {
			...toCompileOptions(reader),
			mode:
				previewMode === 'world'
					? (draft.palette.mode ?? (dark.current ? 'dark' : 'light'))
					: previewMode,
			contrast: reader.highContrast || more.current ? 'high' : 'standard'
		});
	}

	const preview = $derived(compile(record, mode));

	const prose = $derived(description?.trim().split(/\n+/, 2).filter(Boolean) ?? []);
	let showHistory = $state(false);
	let toggle = $state<HTMLButtonElement>();

	function restore(saved: defs.Theme) {
		theme = saved;
		showHistory = false;
		toggle?.focus();
	}

	function choose(key: string, value: string) {
		theme = chooseTheme(theme, key, value);
	}

	export function pause() {
		return creator?.pause();
	}

	function finish(edited?: defs.Theme) {
		if (edited) theme = edited;
		editing = false;
		creatorDirty = false;
		creatorDraft = undefined;
	}

	onMount(() => {
		return subscribePreferences((value) => {
			reader = value;
		});
	});
</script>

{#snippet tile(label: string, saved: defs.Theme)}
	{@const sample = compile(themeRecord(saved), 'world')}
	<span class="tile" aria-hidden="true" {...sample.attrs} style={declarations(sample.vars)}>
		<span class="ink">Aa <span></span></span>
	</span>
	<span class="caption" dir="auto">{label}</span>
{/snippet}

{#snippet card(label: string, preview: Compiled)}
	<figure aria-label={label} class="m-marked" {...preview.attrs} style={declarations(preview.vars)}>
		<h3 class="m-world__sceneTitle m-flanked" dir="auto">{name?.trim() || 'World title'}</h3>
		<div class="m-divider__root" aria-hidden="true">
			<span class="m-divider__line"></span><span class="m-divider__motif"></span><span
				class="m-divider__line"
			></span>
		</div>
		<div class="m-prose" dir="auto">
			{#each prose as paragraph, index (index)}<p>{paragraph}</p>{:else}<p>
					Add a description to preview the reading face.
				</p>{/each}
		</div>
		<div class="palette" aria-hidden="true">
			<span style:background="var(--accent)"></span>
			<span style:background="var(--ornament)"></span>
			<span style:background="var(--surface)"></span>
			<span style:background="var(--ink)"></span>
		</div>
	</figure>
{/snippet}

<div class="editor">
	<div class="advanced">
		<button type="button" class="m-button m-button--variant_tonal" onclick={() => (editing = true)}>
			<span class="m-icon" aria-hidden="true">palette</span>Open Theme Creator
		</button>
	</div>
	{#if editing}
		<!-- Only public editors receive a publishing account. Private titles stay out of the frame. -->
		<ThemeCreator
			bind:this={creator}
			{theme}
			title={actor ? name : undefined}
			draft={creatorDraft}
			bind:dirty={creatorDirty}
			{finish}
		/>
	{/if}
	{#if actor}
		{#key actor}<ThemeLibrary {actor} {theme} {tile} choose={(saved) => (theme = saved)} />{/key}
	{/if}
	<fieldset>
		<legend class="m-field__label">Starting theme</legend>
		<div class="m-theme-tiles">
			{#each starts as key (key)}
				<label>
					<input
						type="radio"
						name={id}
						checked={sameTheme(theme, { preset: key })}
						onchange={() => (theme = { preset: key })}
					/>
					{@render tile(themeLabel(key), { preset: key })}
				</label>
			{/each}
		</div>
		<p class="m-field__help">Choosing one replaces your current colours and settings.</p>
	</fieldset>

	<div class="preview-controls">
		<LocalChoice
			label="Preview mode"
			options={modes}
			value={mode}
			choose={(next) => {
				mode = next;
			}}
		/>
		<button
			class="m-button m-button--variant_text m-button--size_sm"
			type="button"
			disabled={!theme}
			onclick={() => (theme = undefined)}>Reset to Motet</button
		>
	</div>
	{@render card('Theme preview', preview)}
	{#if reader.plain}
		<p class="m-field__help">Your reading settings hide World themes, including this preview.</p>
	{/if}

	{#if history}
		<button
			class="m-button m-button--variant_text history"
			type="button"
			bind:this={toggle}
			aria-expanded={showHistory}
			onclick={() => (showHistory = !showHistory)}
		>
			<span class="m-icon" aria-hidden="true">history</span>Earlier versions
		</button>
		{#if showHistory}
			{#key JSON.stringify([history.actor, history.world, history.revision])}
				<ThemeHistory request={history} {restore}>
					{#snippet children(saved)}
						{@render card('Earlier theme preview', compile(themeRecord(saved), mode))}
					{/snippet}
				</ThemeHistory>
			{/key}
		{/if}
	{/if}

	<div class="controls">
		{#each ['primary', 'secondary'] as key (key)}
			{@const seed = key === 'primary' ? record.palette.primary : record.palette.secondary}
			<label class="m-field__root"
				><span class="m-field__label"
					>{key === 'primary' ? 'Primary colour' : 'Secondary colour'}</span
				>
				<span class="swatch"
					><input
						type="color"
						value={seed}
						oninput={(event) => choose(key, event.currentTarget.value)}
					/>{seed}</span
				>
			</label>
		{/each}
	</div>
	{#if preview.notes.length}
		<details>
			<summary>Colour adjustments ({preview.notes.length})</summary>
			<ul>
				{#each preview.notes as note, index (index)}<li>{note}</li>{/each}
			</ul>
		</details>
	{/if}
	<div class="controls">
		{#each fields as [key, label] (key)}
			<label class="m-field__root"
				><span class="m-field__label">{label}</span>
				<select value={resolved[key]} onchange={(event) => choose(key, event.currentTarget.value)}>
					{#if key === 'mode' && !resolved.mode}<option value="" disabled>System</option>{/if}
					{#each choices[key] as option (option)}
						<option value={option}
							>{titles.get(option) ?? option.charAt(0).toUpperCase() + option.slice(1)}</option
						>
					{/each}
				</select>
			</label>
		{/each}
	</div>
</div>

<style>
	.editor {
		display: grid;
		gap: 16px;
		grid-template-columns: minmax(0, 1fr);
	}
	fieldset {
		border: 0;
		margin: 0;
		padding: 0;
		min-width: 0;
	}
	.history {
		justify-self: start;
	}
	.editor :global(.m-theme-tiles),
	.controls {
		display: grid;
		gap: 12px;
		grid-template-columns: repeat(auto-fit, minmax(min(100%, 210px), 1fr));
	}
	.editor :global(.m-theme-tiles) {
		margin-block: 8px;
		grid-template-columns: repeat(auto-fill, minmax(min(100%, 168px), 1fr));
	}
	.editor :global(.m-theme-tiles label) {
		position: relative;
		display: flex;
		flex-direction: column;
		gap: 8px;
		box-shadow: inset 0 0 0 1px var(--line);
		border-radius: var(--radius-lg);
		padding: 6px;
		cursor: pointer;
	}
	.editor :global(.m-theme-tiles label:hover) {
		background: var(--surface-quiet);
	}
	.editor :global(.m-theme-tiles input) {
		position: absolute;
		inset: 0;
		opacity: 0;
		cursor: pointer;
	}
	.editor :global(.m-theme-tiles label:has(:checked)) {
		background: var(--accent-soft);
		color: var(--on-accent-soft);
		box-shadow: inset 0 0 0 2px var(--accent);
	}
	.editor :global(.m-theme-tiles label:has(:focus-visible)) {
		outline: 2px solid var(--focus);
		outline-offset: 2px;
	}
	.tile {
		background: var(--grain), var(--finish), var(--surface);
		color: var(--ink);
		border-radius: var(--radius-md);
		overflow: hidden;
	}
	.tile::before {
		content: '';
		display: block;
		height: 58px;
		background:
			var(--grain), var(--finish), linear-gradient(115deg, var(--accent), var(--ornament));
	}
	.ink {
		font: var(--display-weight) calc(22px * var(--display-adjust, 1))/1.1 var(--font-display);
		text-transform: var(--display-case);
		letter-spacing: var(--display-tracking);
		display: flex;
		gap: 8px;
		align-items: center;
		padding-inline: 10px;
		min-height: 44px;
	}
	.ink span {
		width: 14px;
		height: 14px;
		background: var(--accent);
		border-radius: 50%;
	}
	.caption {
		padding: 0 4px 4px;
		font: 600 14px/20px var(--font-ui);
	}
	.palette {
		display: flex;
		gap: 6px;
		margin-top: 16px;
	}
	.palette span {
		width: 28px;
		height: 28px;
		border-radius: 50%;
		box-shadow: inset 0 0 0 1px var(--line-strong);
	}
	.swatch,
	.preview-controls {
		display: flex;
		align-items: center;
		gap: 8px;
		flex-wrap: wrap;
	}
	.preview-controls {
		align-items: end;
		justify-content: space-between;
	}
	input[type='color'] {
		border: 0;
		padding: 0;
		cursor: pointer;
		background: none;
		width: 52px;
		height: 40px;
	}
	.swatch {
		font-family: var(--font-mono);
	}
	.editor :global(select) {
		width: 100%;
		min-width: 0;
		font: inherit;
		border: 1px solid var(--line-strong);
		color: var(--ink);
		background: var(--surface-raised);
		padding: 8px;
		min-height: var(--control-h);
		border-radius: var(--radius-control);
	}
	figure {
		margin: 0;
		overflow-wrap: anywhere;
		padding: 24px;
		background: var(--grain), var(--finish), var(--surface);
		color: var(--ink);
		border: 1px solid var(--line-strong);
		border-radius: var(--radius-lg);
		corner-shape: var(--corner-shape);
	}
	h3 {
		text-align: center;
	}
	.m-divider__root {
		margin-block: 16px;
		color: var(--divider-color);
	}
	.m-prose {
		display: -webkit-box;
		overflow: hidden;
		-webkit-line-clamp: 5;
		line-clamp: 5;
		-webkit-box-orient: vertical;
	}
	summary {
		cursor: pointer;
		color: var(--accent-ink);
	}
</style>
