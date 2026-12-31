<script module lang="ts">
	import type {
		at_motet_pilot_setscenecast as cast,
		at_motet_pilot_worlddefs as defs
	} from '@motet/lexicons';
	import { isString } from '#lib/text.js';
	import { isSceneKey, type SceneView } from '../records.js';

	export function placement(scene: SceneView, config?: defs.Config) {
		return (['location', 'arc'] as const).map((axis) => {
			const entries = (axis === 'location' ? config?.locations : config?.arcs) ?? [];
			const assigned = scene[axis];
			const current = entries.find(({ id }) => id === assigned);

			const options = entries.filter(
				({ id, archived }) => isString(id) && isSceneKey(id) && id !== assigned && !archived
			);

			return {
				axis,
				label: axis === 'location' ? 'Location' : 'Arc',
				assigned,
				current,
				options,
				editable: assigned ? !!current : options.length > 0
			};
		});
	}

	type Fields = ReturnType<typeof placement>;

	// A World settings change can retire or rename a destination without changing the scene.
	export function stillAvailable(
		fields: Fields,
		config: defs.Config | undefined,
		move: cast.Placement
	) {
		return fields.every(({ axis, current, options }) => {
			const target = move[axis];

			if (target === undefined) return true;
			const selected = target === '' ? current : options.find(({ id }) => id === target);
			const entries = axis === 'location' ? config?.locations : config?.arcs;

			return (
				selected &&
				entries?.some(
					({ id, name, archived }) =>
						id === selected.id && name === selected.name && (target === '' || !archived)
				)
			);
		});
	}
</script>

<script lang="ts">
	let {
		fields,
		move = $bindable(),
		disabled
	}: {
		fields: Fields;
		move?: cast.Placement;
		disabled: boolean;
	} = $props();

	function choose({ axis, assigned, options, current }: Fields[number], value: string) {
		if (disabled) return;
		const next = { ...move };

		if (value === (assigned ?? '')) delete next[axis];
		else if (value === '' ? current : options.some(({ id }) => id === value)) next[axis] = value;
		else return;
		move = next.location === undefined && next.arc === undefined ? undefined : next;
	}
</script>

<fieldset {disabled}>
	<legend class="m-field__label">Move scene</legend>
	{#each fields as field (field.axis)}
		{@const { axis, assigned, label, options, current } = field}
		{#if field.editable}
			{@const selected = move?.[axis]}
			{@const destination = options.find(({ id }) => id === selected)}
			<label class="m-field__root">
				<span class="m-field__label">{label}</span>
				<select
					class="m-field__control"
					aria-label={label}
					value={selected ?? assigned ?? ''}
					onchange={(event) => choose(field, event.currentTarget.value)}
				>
					{#if current}
						<option value={current.id}
							>Keep {current.name}{current.archived ? ' (archived)' : ''}</option
						>
						<option value="">Clear {axis}</option>
					{:else}
						<option value="">No {axis}</option>
					{/if}
					{#each options as option (option.id)}
						<option value={option.id}>{option.name}</option>
					{/each}
				</select>
				{#if destination}
					<span class="m-field__help">Move to <bdi>{destination.name}</bdi></span>
				{/if}
			</label>
		{:else if assigned}
			<p class="m-field__help">Keeping the current {axis}. Its name is unavailable.</p>
		{/if}
	{/each}
</fieldset>

<style>
	fieldset {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 10px;
		min-width: 0;
		margin: 0;
		padding: 8px 0 0;
		border: 0;
		overflow-wrap: anywhere;
	}
	select {
		width: 100%;
		min-width: 0;
		text-overflow: ellipsis;
	}
</style>
