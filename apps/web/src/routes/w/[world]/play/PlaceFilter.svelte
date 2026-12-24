<script lang="ts">
	import type { at_motet_pilot_worlddefs as defs } from '@motet/lexicons';
	import type { SceneView } from './records.js';

	let {
		field,
		options,
		scenes,
		selected = $bindable()
	}: {
		field: 'location' | 'arc';
		options: defs.Place[];
		scenes: SceneView[];
		selected: string;
	} = $props();

	const label = $derived(field === 'location' ? 'Locations' : 'Arcs');
	const groups = $derived(Map.groupBy(scenes, (scene) => scene[field]));
</script>

{#if options.length}
	<div class="choices" role="group" aria-label={label}>
		<h2>{label}</h2>
		{#each options as option (option.id)}
			<button
				type="button"
				aria-pressed={selected === option.id}
				onclick={() => (selected = selected === option.id ? '' : option.id)}
			>
				<span class="m-icon" aria-hidden="true"
					>{field === 'location' ? 'location_on' : 'auto_stories'}</span
				>
				<span>
					<bdi>{option.name}</bdi>{option.archived ? ' (archived)' : ''}
					{#if field === 'arc' && option.description}<small dir="auto">{option.description}</small
						>{/if}
				</span>
				<span class="count">{groups.get(option.id)?.length ?? 0}</span>
			</button>
		{/each}
	</div>
	<select aria-label={label} bind:value={selected}>
		<option value="">All {label.toLowerCase()}</option>
		{#each options as option (option.id)}
			<option value={option.id}
				>{option.name}{option.archived ? ' (archived)' : ''} · {groups.get(option.id)?.length ??
					0}</option
			>
		{/each}
	</select>
{/if}

<style>
	.choices {
		display: grid;
		gap: 2px;
	}
	h2 {
		margin: 0 0 6px 8px;
		color: var(--ink-muted);
		font: 600 13px/18px var(--font-ui);
	}
	button,
	select {
		padding-inline: 8px;
		color: var(--ink);
		border-radius: var(--radius-md);
		font: 14px/20px var(--font-ui);
		cursor: pointer;
	}
	button {
		display: grid;
		grid-template-columns: auto minmax(0, 1fr) auto;
		align-items: center;
		gap: 10px;
		min-height: 36px;
		padding-block: 6px;
		text-align: start;
		background: none;
		border: none;
		overflow-wrap: anywhere;
	}
	button:hover {
		background: var(--surface-quiet);
	}
	.count,
	small,
	.m-icon {
		color: var(--ink-muted);
	}
	small,
	.count {
		display: block;
		font: 13px/18px var(--font-ui);
		font-variant-numeric: tabular-nums;
	}
	button[aria-pressed='true'] {
		background: var(--accent-soft);
		color: var(--on-accent-soft);
		font-weight: 600;
	}
	button[aria-pressed='true'] :is(.m-icon, small, .count) {
		color: inherit;
	}
	select {
		display: none;
		min-height: 40px;
		flex: 1 1 0;
		min-width: 0;
		border: 1px solid var(--line-strong);
		background-color: var(--surface);
	}
	@media (max-width: 1059px) {
		.choices {
			display: none;
		}
		select {
			display: block;
		}
	}
</style>
