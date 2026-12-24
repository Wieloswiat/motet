<script lang="ts">
	import type { at_motet_pilot_worlddefs as defs } from '@motet/lexicons';
	import LanguagePicker from '#lib/components/motet/LanguagePicker.svelte';

	let { details = $bindable() }: { details: defs.Details } = $props();
	const id = $props.id();

	function selected(): readonly string[] {
		const code = details.config?.language;

		return code ? [code] : [];
	}

	function select(codes: readonly string[]) {
		if (details.config) details.config.language = codes[0];
	}
</script>

<div class="language">
	<LanguagePicker
		pid="{id}-language"
		label="Main language"
		leading="language"
		multiple={false}
		bind:value={selected, select}
	/>
	{#if details.config?.language}
		<button
			class="m-button m-button--variant_text m-button--size_sm"
			type="button"
			onclick={() => select([])}>Clear language</button
		>
	{/if}
</div>

<style>
	.language {
		display: grid;
		grid-template-columns: minmax(0, 1fr) auto;
		gap: 8px;
		align-items: end;
	}
	@media (max-width: 540px) {
		.language {
			grid-template-columns: minmax(0, 1fr);
		}
		button {
			justify-self: start;
		}
	}
</style>
