<script lang="ts">
	import { onMount } from 'svelte';
	import LocalLanguage from './LocalLanguage.svelte';
	import { localPreferences, timeZones } from '#lib/motet/local-preferences.svelte.js';
	import LocalChoice from '#lib/components/LocalChoice.svelte';

	const prefs = localPreferences();
	let now = $state('');
	let deviceZone = $state('');

	onMount(() => {
		deviceZone = new Intl.DateTimeFormat().resolvedOptions().timeZone;
		now = new Date().toISOString();
	});
</script>

<div class="time-settings">
	<LocalLanguage
		label="Date and time language"
		help="Applies to all accounts in this browser. Posts stay in their original language."
		value={prefs.current.language}
		choose={(language) => prefs.save({ language })}
	/>
	<label class="m-field__root">
		<span class="m-field__label">Time zone</span>
		<select
			class="m-field__control"
			value={prefs.current.zone}
			onchange={(e) => prefs.save({ zone: e.currentTarget.value })}
		>
			<option value="">Device{deviceZone ? ` · ${deviceZone}` : ''}</option>
			{#each timeZones as zone (zone)}<option value={zone}>{zone.replaceAll('_', ' ')}</option
				>{/each}
		</select>
	</label>
	<LocalChoice
		label="Dates"
		value={prefs.current.dates}
		options={[
			['day', '31.03.2026'],
			['local', 'Local style'],
			['iso', '2026-03-31']
		]}
		choose={(dates) => prefs.save({ dates })}
	/>
	<LocalChoice
		label="Clock"
		value={prefs.current.clock}
		options={[
			['local', 'Local style'],
			['12', '12-hour'],
			['24', '24-hour']
		]}
		choose={(clock) => prefs.save({ clock })}
	/>
	{#if now}
		<div class="preview" aria-live="polite">
			<span class="m-icon" aria-hidden="true">schedule</span>
			<time datetime={now}>{prefs.dateLabel(now)}</time>
		</div>
	{/if}
	{#if prefs.issue}<p role="alert">{prefs.issue}</p>{/if}
</div>

<style>
	.time-settings {
		display: grid;
		gap: 22px;
		max-width: 560px;
	}
	label {
		min-width: 0;
	}
	select {
		max-width: 320px;
		min-width: 0;
	}
	.preview {
		display: flex;
		align-items: center;
		gap: 8px;
		color: var(--ink-muted);
	}
</style>
