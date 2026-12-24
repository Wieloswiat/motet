<script lang="ts">
	import { languages } from '#lib/components/motet/LanguagePicker.svelte';

	let {
		label,
		help,
		value,
		choose
	}: {
		label: string;
		help: string;
		value: string;
		choose: (value: string) => void;
	} = $props();

	const id = $props.id();
</script>

<div class="m-field__root">
	<label class="m-field__label" for={id}>{label}</label>
	<select
		class="m-field__control"
		{id}
		aria-describedby="{id}-help"
		{value}
		onchange={(e) => choose(e.currentTarget.value)}
	>
		<option value="">Browser language</option>
		{#each languages as { code, name } (code)}<option value={code}>{name}</option>{/each}
	</select>
	<span class="m-field__help" id="{id}-help">{help}</span>
</div>

<style>
	select {
		max-width: min(320px, 100%);
	}
</style>
