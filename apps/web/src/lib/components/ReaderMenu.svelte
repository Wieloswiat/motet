<script lang="ts">
	import { onMount } from 'svelte';
	import {
		DEFAULT_PREFERENCES,
		getPreferences,
		subscribePreferences,
		updatePreferences,
		type ParagraphChoice,
		type StoredPreferences,
		type ThemeChoice
	} from '#lib/motet/preferences.js';

	let { compact = false }: { compact?: boolean } = $props();
	let prefs = $state<StoredPreferences>({ ...DEFAULT_PREFERENCES });

	onMount(() => {
		prefs = getPreferences();

		return subscribePreferences((next) => {
			prefs = next;
		});
	});

	const themeOptions: ReadonlyArray<{ value: ThemeChoice; label: string }> = [
		{ value: 'system', label: 'System' },
		{ value: 'light', label: 'Light' },
		{ value: 'dark', label: 'Dark' },
		{ value: 'contrast-light', label: 'High contrast light' },
		{ value: 'contrast-dark', label: 'High contrast dark' }
	];

	const paragraphOptions: ReadonlyArray<{ value: ParagraphChoice; label: string }> = [
		{ value: 'world', label: 'World' },
		{ value: 'spaced', label: 'Spaced' },
		{ value: 'indented', label: 'Indented' }
	];

	let visibleThemes = $derived(
		compact && !prefs.theme.startsWith('contrast-') ? themeOptions.slice(0, 3) : themeOptions
	);

	function setTheme(theme: ThemeChoice): void {
		prefs = updatePreferences({ theme });
	}

	function setParagraphs(paragraphs: ParagraphChoice): void {
		prefs = updatePreferences({ paragraphs });
	}
</script>

{#snippet toggle(label: string, checked: boolean, patch: Partial<StoredPreferences>)}
	<label class="reader-row">
		<span class="reader-label">{label}</span>
		<button
			type="button"
			class="m-switch__root"
			role="switch"
			aria-label={label}
			aria-checked={checked}
			onclick={() => updatePreferences(patch)}><span class="m-switch__thumb"></span></button
		>
	</label>
{/snippet}

<div class="reader-body">
	<fieldset class="reader-group">
		<legend class="m-field__label">{compact ? 'Appearance' : 'Theme'}</legend>
		<div class="reader-pills" role="group" aria-label="Theme">
			{#each visibleThemes as option (option.value)}
				<button
					type="button"
					class="m-chip m-chip--kind_filter"
					aria-pressed={prefs.theme === option.value}
					onclick={() => setTheme(option.value)}
				>
					{option.label}
				</button>
			{/each}
		</div>
	</fieldset>

	{#if !compact}
		<fieldset class="reader-group">
			<legend class="m-field__label">Paragraphs</legend>
			<div class="reader-pills" role="group" aria-label="Paragraph style">
				{#each paragraphOptions as option (option.value)}
					<button
						type="button"
						class="m-chip m-chip--kind_filter"
						aria-pressed={prefs.paragraphs === option.value}
						onclick={() => setParagraphs(option.value)}
					>
						{option.label}
					</button>
				{/each}
			</div>
		</fieldset>

		<div class="reader-toggles">
			{@render toggle('Plain display text', prefs.plainDisplay, {
				plainDisplay: !prefs.plainDisplay
			})}
			{@render toggle('Focus mode', prefs.focus, { focus: !prefs.focus })}
			{@render toggle('World decoration', prefs.decoration === 'on', {
				decoration: prefs.decoration === 'on' ? 'off' : 'on'
			})}
			{@render toggle('Use Motet appearance', prefs.plain, { plain: !prefs.plain })}
			{@render toggle('Hide unread counts', prefs.hideCounts, { hideCounts: !prefs.hideCounts })}
			{@render toggle('Reduce motion', prefs.reduceMotion, { reduceMotion: !prefs.reduceMotion })}
			{@render toggle('Reduce transparency', prefs.reduceTransparency, {
				reduceTransparency: !prefs.reduceTransparency
			})}
		</div>
	{/if}
</div>

<style>
	.reader-body {
		display: grid;
		gap: 14px;
	}
	.reader-group {
		min-width: 0;
		margin: 0;
		padding: 0;
		border: 0;
		display: grid;
		gap: 8px;
	}
	.reader-pills {
		display: flex;
		flex-wrap: wrap;
		gap: 6px;
	}
	.reader-toggles {
		display: grid;
		gap: 10px;
		padding-top: 8px;
		border-top: 1px solid var(--line);
	}
	.reader-row {
		display: flex;
		align-items: center;
		justify-content: space-between;
		min-height: 36px;
		gap: 12px;
	}
	.reader-label {
		font-size: 13.5px;
		line-height: 18px;
		color: var(--ink);
	}
</style>
