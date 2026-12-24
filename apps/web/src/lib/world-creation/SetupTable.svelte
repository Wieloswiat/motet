<script module lang="ts">
	const groups = [
		[
			'genre',
			'Genre',
			[
				'Fantasy',
				'Horror',
				'Mystery',
				'Sci-fi',
				'Post-apocalyptic',
				'Historical',
				'Modern',
				'Weird West',
				'Strategy'
			]
		],
		['system', 'Game system', ['Freeform', 'Dice checks']],
		['pace', 'Posting pace', ['Daily', 'Twice a week', 'Weekly', 'Every two weeks']]
	] as const;

	type Key = (typeof groups)[number][0];

	const examples = {
		genre: 'e.g. Space opera',
		system: 'e.g. Mothership 1e',
		pace: 'e.g. One post per weekend'
	};

	export type TableChoices = Partial<
		Record<Key, { editing: boolean; draft?: string; previous?: string }>
	>;
</script>

<script lang="ts">
	import type { at_motet_pilot_worlddefs as defs } from '@motet/lexicons';

	let {
		config = $bindable(),
		choices = $bindable()
	}: { config: defs.Config; choices: TableChoices } = $props();

	function select(key: Key, editing: boolean, value?: string) {
		const choice = choices[key];

		if (editing) {
			// A preset offered as starting text isn't a draft until the owner edits it.
			const draft = choice?.previous ? choice.draft : config[key];
			choices[key] = { editing: false, draft };
			config[key] = value ?? choice?.previous;
		} else if (value !== undefined) {
			config[key] = config[key] === value ? undefined : value;
		} else {
			choices[key] = { editing: true, previous: config[key], draft: choice?.draft };
			config[key] = choice?.draft ?? config[key];
		}
	}

	function markEdited(key: Key) {
		const choice = choices[key];

		if (choice) choice.previous = undefined;
		else choices[key] = { editing: true };
	}
</script>

{#each groups as [key, title, options] (key)}
	{@const editing =
		choices[key]?.editing ?? (!!config[key] && !options.some((item) => item === config[key]))}
	<fieldset>
		<legend class="m-field__label">{title}</legend>
		<div class="chips">
			{#each options as option (option)}
				{@const selected = !editing && config[key] === option}
				<button
					type="button"
					class="m-chip m-chip--kind_filter"
					aria-pressed={selected}
					onclick={() => select(key, editing, option)}>{option}</button
				>
			{/each}
			<button
				type="button"
				class="m-chip m-chip--kind_filter"
				aria-pressed={editing}
				onclick={() => select(key, editing)}>Custom</button
			>
		</div>
		{#if editing}
			<div class="m-input__root">
				<input
					class="m-input__control"
					aria-label="Custom {title.toLowerCase()}"
					placeholder={examples[key]}
					maxlength="160"
					oninput={() => markEdited(key)}
					bind:value={config[key]}
				/>
			</div>
		{/if}
	</fieldset>
{/each}

<style>
	fieldset {
		margin: 0;
		padding: 0;
		border: 0;
		min-width: 0;
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 10px;
	}
	legend {
		padding: 0;
		margin-bottom: 8px;
	}
	.chips {
		display: flex;
		flex-wrap: wrap;
		gap: 8px;
	}
</style>
