<script lang="ts">
	import { Popover } from '@ark-ui/svelte/popover';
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

	function setTheme(theme: ThemeChoice): void {
		prefs = updatePreferences({ theme });
	}

	function setParagraphs(paragraphs: ParagraphChoice): void {
		prefs = updatePreferences({ paragraphs });
	}
</script>

<Popover.Root positioning={{ placement: 'bottom-end', gutter: 8 }}>
	<Popover.Trigger class="m-button m-button--variant_text m-button--size_sm">
		Appearance
	</Popover.Trigger>
	<Popover.Positioner class="reader-pos">
		<Popover.Content class="m-popover__root reader-pop">
			<div class="m-popover__header">
				<Popover.Title class="m-popover__title">Reading and appearance</Popover.Title>
				<Popover.CloseTrigger
					class="m-button m-button--variant_text m-button--size_sm"
					aria-label="Close appearance settings"
				>
					Close
				</Popover.CloseTrigger>
			</div>
			<div class="m-popover__body reader-body">
				<fieldset class="reader-group">
					<legend class="m-field__label">Theme</legend>
					<div class="reader-pills" role="group" aria-label="Theme">
						{#each themeOptions as option (option.value)}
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
					<div class="reader-row">
						<span class="reader-label" id="pref-plain-display">Plain display text</span>
						<button
							type="button"
							role="switch"
							class="m-switch__root"
							aria-labelledby="pref-plain-display"
							aria-checked={prefs.plainDisplay}
							onclick={() => (prefs = updatePreferences({ plainDisplay: !prefs.plainDisplay }))}
						>
							<span class="m-switch__thumb"></span>
						</button>
					</div>

					<div class="reader-row">
						<span class="reader-label" id="pref-focus">Focus mode</span>
						<button
							type="button"
							role="switch"
							class="m-switch__root"
							aria-labelledby="pref-focus"
							aria-checked={prefs.focus}
							onclick={() => (prefs = updatePreferences({ focus: !prefs.focus }))}
						>
							<span class="m-switch__thumb"></span>
						</button>
					</div>

					<div class="reader-row">
						<span class="reader-label" id="pref-decor">World decoration</span>
						<button
							type="button"
							role="switch"
							class="m-switch__root"
							aria-labelledby="pref-decor"
							aria-checked={prefs.decoration === 'on'}
							onclick={() =>
								(prefs = updatePreferences({
									decoration: prefs.decoration === 'on' ? 'off' : 'on'
								}))}
						>
							<span class="m-switch__thumb"></span>
						</button>
					</div>

					<div class="reader-row">
						<span class="reader-label" id="pref-plain">Use Motet appearance</span>
						<button
							type="button"
							role="switch"
							class="m-switch__root"
							aria-labelledby="pref-plain"
							aria-checked={prefs.plain}
							onclick={() => (prefs = updatePreferences({ plain: !prefs.plain }))}
						>
							<span class="m-switch__thumb"></span>
						</button>
					</div>

					<div class="reader-row">
						<span class="reader-label" id="pref-counts">Hide unread counts</span>
						<button
							type="button"
							role="switch"
							class="m-switch__root"
							aria-labelledby="pref-counts"
							aria-checked={prefs.hideCounts}
							onclick={() => (prefs = updatePreferences({ hideCounts: !prefs.hideCounts }))}
						>
							<span class="m-switch__thumb"></span>
						</button>
					</div>

					<div class="reader-row">
						<span class="reader-label" id="pref-motion">Reduce motion</span>
						<button
							type="button"
							role="switch"
							class="m-switch__root"
							aria-labelledby="pref-motion"
							aria-checked={prefs.reduceMotion}
							onclick={() => (prefs = updatePreferences({ reduceMotion: !prefs.reduceMotion }))}
						>
							<span class="m-switch__thumb"></span>
						</button>
					</div>

					<div class="reader-row">
						<span class="reader-label" id="pref-trans">Reduce transparency</span>
						<button
							type="button"
							role="switch"
							class="m-switch__root"
							aria-labelledby="pref-trans"
							aria-checked={prefs.reduceTransparency}
							onclick={() =>
								(prefs = updatePreferences({ reduceTransparency: !prefs.reduceTransparency }))}
						>
							<span class="m-switch__thumb"></span>
						</button>
					</div>
				</div>
			</div>
		</Popover.Content>
	</Popover.Positioner>
</Popover.Root>

<style>
	:global(.reader-pos) {
		z-index: 65;
	}
	:global(.reader-pop) {
		--popover-w: 340px;
	}
	.reader-body {
		display: grid;
		gap: 14px;
	}
	.reader-group {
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
		gap: 12px;
	}
	.reader-label {
		font-size: 13.5px;
		line-height: 18px;
		color: var(--ink);
	}
</style>
