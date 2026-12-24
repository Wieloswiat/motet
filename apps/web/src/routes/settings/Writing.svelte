<script lang="ts">
	import LocalLanguage from './LocalLanguage.svelte';
	import { localPreferences } from '#lib/motet/local-preferences.svelte.js';
	import LocalChoice from '#lib/components/LocalChoice.svelte';
	import LocalSwitch from '#lib/components/LocalSwitch.svelte';

	const prefs = localPreferences();
</script>

<div class="writing-settings">
	<LocalChoice
		label="Editor font"
		value={prefs.current.mono ? 'mono' : 'reading'}
		options={[
			['reading', 'Reading'],
			['mono', 'Monospace']
		]}
		choose={(face) => prefs.save({ mono: face === 'mono' })}
	/>
	<LocalLanguage
		label="Writing language"
		help="For spelling and word counts across accounts in this browser. Not published with your posts."
		value={prefs.current.writing}
		choose={(writing) => prefs.save({ writing })}
	/>
	<div>
		<LocalSwitch
			label="Check spelling in public drafts"
			help="Uses your browser’s spelling service and installed dictionaries. Off in members-only scenes."
			checked={prefs.current.spellcheck}
			change={(spellcheck) => prefs.save({ spellcheck })}
		/>
		<LocalSwitch
			label="Show word count"
			help="Count words as you write a post."
			checked={prefs.current.words}
			change={(words) => prefs.save({ words })}
		/>
		<LocalSwitch
			label="Allow saving public drafts"
			help="Save manually on this device. Turning this off keeps existing drafts. Members-only drafts stay in the open tab."
			checked={prefs.current.saveDrafts}
			change={(saveDrafts) => prefs.save({ saveDrafts })}
		/>
	</div>
	{#if prefs.issue}<p role="alert">{prefs.issue}</p>{/if}
</div>

<style>
	.writing-settings {
		display: grid;
		gap: 22px;
		max-width: 600px;
	}
</style>
