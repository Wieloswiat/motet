<script lang="ts">
	import { onMount } from 'svelte';
	import {
		DEFAULT_PREFERENCES,
		getPreferences,
		subscribePreferences,
		TEXT_SIZE,
		updatePreferences,
		type StoredPreferences
	} from '#lib/motet/preferences.js';
	import { world } from '#lib/motet/world.js';
	import LocalChoice from './LocalChoice.svelte';
	import LocalSwitch from './LocalSwitch.svelte';

	let { compact = false }: { compact?: boolean } = $props();
	let prefs = $state.raw<StoredPreferences>(DEFAULT_PREFERENCES);
	const id = $props.id();
	const preview = { world: 'motet' };

	onMount(() => {
		prefs = getPreferences();

		return subscribePreferences((next) => {
			prefs = next;
		});
	});

	const modes = [
		['world', 'World', 'routine'],
		['system', 'System', 'contrast'],
		['light', 'Light', 'light_mode'],
		['dark', 'Dark', 'dark_mode']
	] as const;

	const faces = [
		['world', 'World’s choice'],
		['serif', 'Serif'],
		['sans', 'Sans'],
		['system', 'System']
	] as const;

	const densities = [
		['world', 'World'],
		['comfortable', 'Comfortable'],
		['standard', 'Standard'],
		['compact', 'Compact']
	] as const;

	const paragraphs = [
		['world', 'World'],
		['spaced', 'Spaced'],
		['indented', 'Indented']
	] as const;
</script>

{#if compact}
	<fieldset>
		<legend class="m-field__label">Appearance</legend>
		<div class="reader-pills">
			{#each modes as [theme, label] (theme)}
				<button
					type="button"
					class="m-chip m-chip--kind_filter"
					aria-pressed={prefs.theme === theme}
					onclick={() => updatePreferences({ theme })}>{label}</button
				>
			{/each}
		</div>
	</fieldset>
{:else}
	<div class="reader">
		<div class="reader-body">
			<div class="controls">
				<LocalChoice
					label="Mode"
					options={modes}
					value={prefs.theme}
					choose={(theme) => updatePreferences({ theme })}
				/>
				<LocalChoice
					label="Reading face"
					options={faces}
					value={prefs.readingFont}
					choose={(readingFont) => updatePreferences({ readingFont })}
				/>
				<div class="m-slider__root">
					<div class="m-slider__header">
						<label class="m-slider__label" for={id}>Text size</label>
						<output class="m-slider__value" for={id}>{prefs.textSize}%</output>
					</div>
					<input
						class="m-slider__control"
						{id}
						type="range"
						min={TEXT_SIZE.min}
						max={TEXT_SIZE.max}
						step={TEXT_SIZE.step}
						value={prefs.textSize}
						aria-valuetext={`${prefs.textSize}%`}
						style:--fill={`${(100 * (prefs.textSize - TEXT_SIZE.min)) / (TEXT_SIZE.max - TEXT_SIZE.min)}%`}
						oninput={(event) => updatePreferences({ textSize: event.currentTarget.valueAsNumber })}
					/>
				</div>
				<LocalChoice
					label="Density"
					options={densities}
					value={prefs.density}
					choose={(density) => updatePreferences({ density })}
				/>
				<LocalChoice
					label="Paragraphs"
					options={paragraphs}
					value={prefs.paragraphs}
					choose={(paragraphs) => updatePreferences({ paragraphs })}
				/>
			</div>

			<figure>
				<figcaption>Reading preview</figcaption>
				<div {@attach world(preview)} class="sample m-marked">
					<h3 class="m-world__sceneTitle m-flanked">At first light</h3>
					<div class="m-prose m-prose--lead">
						<p>
							The tide had turned. A single lantern drifted down the river, bright against the
							reeds.
						</p>
						<p>Then a second light answered from the far bank.</p>
					</div>
				</div>
			</figure>

			<div class="toggles">
				<LocalSwitch
					label="World decoration"
					help="Show ornaments, art and textures."
					checked={prefs.decoration === 'on'}
					change={(on) => updatePreferences({ decoration: on ? 'on' : 'off' })}
				/>
				<LocalSwitch
					label="Use Motet appearance in every World"
					help="Keep your reading choices and skip World themes."
					checked={prefs.plain}
					change={(plain) => updatePreferences({ plain })}
				/>
				<LocalSwitch
					label="Plain display text"
					help="Use the interface font for titles and names."
					checked={prefs.plainDisplay}
					change={(plainDisplay) => updatePreferences({ plainDisplay })}
				/>
				<LocalSwitch
					label="High contrast"
					help="Increase contrast for text and controls."
					checked={prefs.highContrast}
					change={(highContrast) => updatePreferences({ highContrast })}
				/>
				<LocalSwitch
					label="Reduce motion"
					help="Limit transitions and stop scrolling effects."
					checked={prefs.reduceMotion}
					change={(reduceMotion) => updatePreferences({ reduceMotion })}
				/>
				<LocalSwitch
					label="Reduce transparency"
					help="Use solid backgrounds for menus and navigation."
					checked={prefs.reduceTransparency}
					change={(reduceTransparency) => updatePreferences({ reduceTransparency })}
				/>
				<LocalSwitch
					label="Focus mode"
					help="Dim the top bar and hide the scene sidebar."
					checked={prefs.focus}
					change={(focus) => updatePreferences({ focus })}
				/>
				<LocalSwitch
					label="Hide unread counts"
					help="Hide number badges on navigation icons."
					checked={prefs.hideCounts}
					change={(hideCounts) => updatePreferences({ hideCounts })}
				/>
			</div>
		</div>
	</div>
{/if}

<style>
	fieldset {
		min-width: 0;
		margin: 0;
		padding: 0;
		border: 0;
	}
	.reader-pills {
		display: flex;
		flex-wrap: wrap;
		gap: 6px;
		margin-top: 6px;
	}
	.reader {
		container-type: inline-size;
	}
	.reader-body,
	.controls,
	figure {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 18px;
	}
	.reader-body {
		align-items: start;
		column-gap: 24px;
	}
	.controls {
		container-type: inline-size;
	}
	.controls :global(.m-segmented__root) {
		display: flex;
	}
	.controls :global(.m-segmented__item) {
		justify-content: center;
		flex: 1 0 auto;
		padding-inline: 8px;
	}
	@container (max-width: 350px) {
		.controls :global(.m-segmented__item) {
			padding-inline: 5px;
		}
	}
	@container (320px <= width <= 350px) {
		.controls :global(.m-icon) {
			display: none;
		}
	}
	@container (width < 320px) {
		.controls :global(.m-segmented__root:has(> :nth-child(4))) {
			display: grid;
			grid-template-columns: repeat(2, minmax(0, 1fr));
		}
	}
	figure {
		margin: 0;
		gap: 8px;
	}
	figcaption {
		font: 600 13px/18px var(--font-ui);
		color: var(--ink-muted);
	}
	.sample {
		padding: 20px;
		border: 1px solid var(--line);
		border-radius: var(--radius-lg);
		background-color: var(--surface);
		background-image: var(--grain);
		color: var(--ink);
		overflow-wrap: anywhere;
	}
	.sample h3 {
		margin-bottom: calc(var(--post-gap) / 2);
	}
	@container (min-width: 640px) {
		.reader-body {
			grid-template-columns: minmax(0, 1.15fr) minmax(0, 1fr);
		}
		figure {
			grid-column: 2;
			grid-row: 1 / span 2;
			position: sticky;
			top: calc(var(--chrome-offset, 72px) + 8px);
		}
	}
</style>
