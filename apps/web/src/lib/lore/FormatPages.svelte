<script lang="ts">
	let {
		label,
		empty,
		choices,
		titles,
		selected,
		onpick
	}: {
		label: string;
		empty: string;
		choices: string[];
		titles: Map<string, string>;
		selected?: string;
		onpick: (id: string) => void;
	} = $props();

	let query = $state('');
	const filter = $derived(query.trim().toLowerCase());

	const results = $derived(
		choices.filter(
			(id) => id !== selected && (!filter || titles.get(id)?.toLowerCase().includes(filter))
		)
	);
</script>

<div class="m-field__root">
	<span class="m-field__label">{label}</span>
	<div class="chooser">
		<div class="m-input__root">
			<span class="m-input__addon" data-side="start" aria-hidden="true"
				><span class="m-icon" aria-hidden="true">search</span></span
			>
			<input
				class="m-input__control"
				type="search"
				aria-label={`Filter ${label.toLowerCase()}`}
				placeholder="Filter by title"
				bind:value={query}
			/>
		</div>
		<select
			aria-label={label}
			value={selected ?? ''}
			onchange={(event) => {
				const control = event.currentTarget;
				onpick(control.value);
				query = '';
			}}
		>
			<option value="">{empty}</option>
			{#if selected}
				<option value={selected}
					>{choices.includes(selected) ? titles.get(selected) : 'Unavailable'}</option
				>
			{/if}
			{#each results as id (id)}<option value={id}>{titles.get(id)}</option>{/each}
		</select>
	</div>
	{#if filter}<span class="m-meta"
			>{results.length} {results.length === 1 ? 'match' : 'matches'}</span
		>{/if}
</div>

<style>
	.chooser {
		display: flex;
		flex-wrap: wrap;
		gap: 8px;
	}
	.m-input__root {
		flex: 1 1 160px;
		min-width: 0;
	}
	select {
		flex: 2 1 220px;
		min-width: 0;
		padding-inline: 10px;
		min-height: var(--control-h);
		border: 1px solid var(--line);
		border-radius: var(--radius-control);
		background: var(--surface-raised);
		color: var(--ink);
		text-overflow: ellipsis;
	}
</style>
