<script lang="ts">
	import type { at_motet_pilot_worlddefs as defs } from '@motet/lexicons';
	import { tick } from 'svelte';
	import { nextTid } from '#lib/tid.js';
	import { placeLimit } from './places.js';

	let {
		kind,
		config = $bindable(),
		saved
	}: {
		kind: 'locations' | 'arcs';
		config: defs.Config;
		saved?: defs.Config;
	} = $props();

	const entries = $derived(config[kind] ?? []);
	const label = $derived(kind === 'locations' ? 'Location' : 'Arc');
	let selected = $state('');
	let name = $state<HTMLInputElement>();

	async function add() {
		if (entries.length >= placeLimit) return;
		selected = nextTid();
		config[kind] = [...entries, { id: selected, name: '' }];
		await tick();
		name?.focus();
	}

	function discard(id: string) {
		const remaining = entries.filter((entry) => entry.id !== id);
		config[kind] = remaining.length ? remaining : saved?.[kind];
	}
</script>

<div class="list">
	<div class="row">
		<p>{kind === 'locations' ? 'Where scenes take place' : 'Storylines that connect scenes'}</p>
		<span class="m-field__help">{entries.length} / {placeLimit}</span>
	</div>
	{#if entries.length}
		<p class="m-field__help">
			Archiving keeps past scenes together and hides this choice for new scenes.
		</p>
	{/if}
	{#each entries as entry (entry.id)}
		{@const open = selected === entry.id}
		{@const published = saved?.[kind]?.find((place) => place.id === entry.id)}
		<div class="entry" class:open>
			<div class="row">
				<button
					class="edit"
					type="button"
					aria-expanded={open}
					onclick={() => (selected = open ? '' : entry.id)}
				>
					<span class="m-icon" aria-hidden="true">{open ? 'expand_less' : 'expand_more'}</span>
					<span
						><strong>{entry.name || `New ${label.toLowerCase()}`}</strong>
						{#if entry.archived}<span class="m-field__help">Archived</span>{/if}</span
					>
				</button>
				{#if published}
					<button
						class="m-button m-button--variant_text m-button--size_sm"
						type="button"
						aria-label="{entry.archived ? 'Restore' : 'Archive'} {entry.name}"
						onclick={() => (entry.archived = entry.archived ? undefined : true)}
					>
						{entry.archived ? 'Restore' : 'Archive'}
					</button>
				{:else}
					<button
						class="m-button m-button--variant_text m-button--size_sm"
						type="button"
						aria-label="Remove {entry.name || `new ${label.toLowerCase()}`}"
						onclick={() => discard(entry.id)}>Remove</button
					>
				{/if}
			</div>
			{#if open}
				<div class="fields">
					<label class="m-field__root"
						><span class="m-field__label">{label} name</span>
						<span class="m-input__root"
							><input
								class="m-input__control"
								required
								maxlength="160"
								bind:this={name}
								bind:value={entry.name}
							/></span
						>
					</label>
					<label class="m-textarea__root"
						><span class="m-field__label">Description</span>
						<textarea
							class="m-textarea__control"
							rows="3"
							maxlength="480"
							bind:value={entry.description}></textarea>
					</label>
				</div>
			{/if}
		</div>
	{/each}
	{#if entries.length < placeLimit}
		<button type="button" class="m-button m-button--variant_outline" onclick={add}>
			<span class="m-icon" aria-hidden="true">add</span>Add {label.toLowerCase()}
		</button>
	{/if}
</div>

<style>
	.list,
	.fields {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 12px;
	}
	.list > button {
		justify-self: start;
	}
	.row,
	.edit {
		display: flex;
		align-items: center;
		gap: 8px;
	}
	.row {
		justify-content: space-between;
		flex-wrap: wrap;
	}
	.edit {
		text-align: start;
		flex: 1 1 140px;
		min-width: 0;
		min-height: 44px;
		cursor: pointer;
	}
	.edit .m-field__help {
		display: block;
	}
	.entry {
		background: var(--surface-raised);
		border: 1px solid var(--line);
		border-radius: var(--radius-md);
	}
	.entry.open {
		border-color: var(--line-strong);
		box-shadow: var(--elevation-1);
	}
	.entry .row {
		padding: 6px 12px;
	}
	.fields {
		border-top: 1px solid var(--line);
		padding: 16px;
	}
</style>
