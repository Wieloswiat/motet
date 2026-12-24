<script lang="ts" generics="T extends string">
	let {
		label,
		value,
		options,
		choose
	}: {
		label: string;
		value: T;
		options: readonly (readonly [T, string, string?])[];
		choose: (value: T) => void;
	} = $props();

	const group = $props.id();
</script>

<fieldset>
	<legend class="m-field__label">{label}</legend>
	<div class="m-segmented__root">
		{#each options as [key, text, icon] (key)}
			<label class="m-segmented__item">
				<input type="radio" name={group} checked={value === key} onchange={() => choose(key)} />
				{#if icon}<span class="m-icon" aria-hidden="true">{icon}</span>{/if}{text}
			</label>
		{/each}
	</div>
</fieldset>

<style>
	fieldset {
		margin: 0;
		padding: 0;
		border: 0;
		min-width: 0;
	}
	legend {
		padding: 0;
		margin-bottom: 6px;
	}
	.m-segmented__root {
		flex-wrap: wrap;
	}
	input {
		position: absolute;
		inset: 0;
		opacity: 0;
		cursor: pointer;
	}
	label:has(:checked) {
		background: var(--surface-raised);
		color: var(--ink);
		box-shadow: var(--elevation-1), var(--edge-light);
	}
	label:has(:focus-visible) {
		outline: 2px solid var(--focus);
	}
</style>
