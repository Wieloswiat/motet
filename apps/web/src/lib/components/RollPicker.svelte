<script lang="ts">
	import DiceNotation from './DiceNotation.svelte';
	import { notation, rollHelp, rollRequest, type RollRequest } from './dice.js';

	let { roll = $bindable(), disabled }: { roll?: RollRequest; disabled: boolean } = $props();
	const sizes = [2, 4, 6, 8, 10, 12, 20, 100];
	let custom = $state(false);
	const other = $derived(roll && (custom || !sizes.includes(roll.sides)));
	const valid = $derived(roll && rollRequest(roll));

	function toggle(): void {
		custom = false;
		roll = roll ? undefined : { count: 1, sides: 20, modifier: 0 };
	}

	function select(size: string): void {
		custom = size === 'other';

		if (roll && !custom) roll.sides = Number(size);
	}

	// Enter in a number field should not publish someone's writing.
	function edit(event: KeyboardEvent): void {
		if (event.key === 'Enter') event.preventDefault();
	}
</script>

<div class="roll">
	<button
		class="m-button m-button--variant_text m-button--size_sm"
		type="button"
		{disabled}
		aria-expanded={!!roll}
		onclick={toggle}
	>
		<span class="m-icon" aria-hidden="true">casino</span>{roll ? 'Remove roll' : 'Add roll'}
	</button>
	{#if roll}
		<span class="m-field__help" aria-live="polite">
			{#if valid}Roll <strong>{notation(valid)}</strong> on admission
			{:else}{rollHelp}{/if}
		</span>
		<DiceNotation
			label="Type dice"
			current={valid}
			{disabled}
			apply={(next) => {
				custom = false;
				roll = next;
			}}
		/>
		<fieldset {disabled}>
			<legend class="m-visually-hidden">Roll with this post</legend>
			<label class="m-field__label"
				>Dice count
				<input
					class="m-field__control"
					type="number"
					min="1"
					max="20"
					required
					bind:value={roll.count}
					onkeydown={edit}
				/>
			</label>
			<label class="m-field__label"
				>Die size
				<select
					class="m-field__control"
					value={other ? 'other' : roll.sides}
					onchange={(event) => select(event.currentTarget.value)}
				>
					{#each sizes as sides (sides)}<option value={sides}>d{sides}</option>{/each}
					<option value="other">Other</option>
				</select>
			</label>
			{#if other}
				<label class="m-field__label"
					>Sides
					<input
						class="m-field__control"
						type="number"
						min="2"
						max="1000"
						required
						bind:value={roll.sides}
						onkeydown={edit}
					/>
				</label>
			{/if}
			<label class="m-field__label"
				>Modifier
				<input
					class="m-field__control"
					type="number"
					min="-1000"
					max="1000"
					required
					bind:value={roll.modifier}
					onkeydown={edit}
				/>
			</label>
		</fieldset>
	{/if}
</div>

<style>
	.roll,
	fieldset {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 8px;
		min-width: 0;
	}
	.roll {
		padding: 6px 14px;
	}
	fieldset {
		width: 100%;
		padding-block-end: 6px;
	}
	label {
		display: grid;
		gap: 4px;
		flex: 1 1 5.5rem;
		max-width: 8rem;
		min-width: 0;
	}
	input,
	select {
		min-width: 0;
		width: 100%;
		padding-inline: 8px;
	}
</style>
