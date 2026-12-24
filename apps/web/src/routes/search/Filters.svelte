<script lang="ts">
	import { resolve } from '$app/paths';
	import type { Lane } from '@motet/design/engine';
	import type { at_motet_pilot_querydefs as defs } from '@motet/lexicons';
	import LanguagePicker from '#lib/components/motet/LanguagePicker.svelte';
	import Tags from '#lib/world-management/Tags.svelte';
	import { worldLabel, worldHandle } from '#lib/motet/world-name.js';
	import { queryText, type Search } from './search.js';

	let { filters, worlds }: { filters: Search; worlds: defs.World[] } = $props();

	let scope = $derived(
		!filters.world ? 'everywhere' : worlds.some((w) => w.did === filters.world) ? 'mine' : 'one'
	);

	let lane: Lane = $derived(
		filters.lane === 'ic' || filters.lane === 'ooc' ? filters.lane : 'both'
	);

	let languages: readonly string[] = $derived(filters.language);
	let genres: string[] | undefined = $derived(filters.genre);
	let archived = $derived(filters.archived);
	let from = $derived(filters.from);
	let to = $derived(filters.to);

	async function toggle(clicked: 'ic' | 'ooc') {
		await import('@motet/design/engine');
		lane = window.Motet.nextLane(lane, clicked);
	}
</script>

<div class="row">
	<h2>Filters</h2>
	<a
		class="m-button m-button--variant_text m-button--size_sm"
		href={resolve(`/search?kind=${filters.kind}&q=${encodeURIComponent(queryText(filters))}`)}
		>Clear all</a
	>
</div>
<fieldset class="m-fieldset__root">
	<legend class="m-fieldset__legend">Search in</legend>
	<div class="m-radio__root">
		{#each [['everywhere', 'All public Worlds'], ['mine', 'Your Worlds'], ['one', 'One World']] as [value, label] (value)}
			{#if value !== 'mine' || worlds.length}
				<label class="m-radio__item">
					<input class="m-radio__control" type="radio" name="scope" {value} bind:group={scope} />
					<span class="m-radio__label">{label}</span>
				</label>
			{/if}
		{/each}
	</div>
	{#if scope === 'mine'}
		<label class="m-field__root">
			<span class="m-field__label">World with your public posts</span>
			<select class="m-select__trigger" name="world" required value={filters.world}>
				<option value="">Choose a World</option>
				{#each worlds as entry (entry.did)}
					<option value={entry.did}>{worldLabel(entry)} · {worldHandle(entry) ?? entry.did}</option>
				{/each}
			</select>
		</label>
	{:else if scope === 'one'}
		<label class="m-field__root">
			<span class="m-field__label">Public World</span>
			<span class="m-input__root"
				><input
					class="m-input__control"
					name="world"
					placeholder="@handle or DID"
					value={filters.world}
					maxlength="2048"
					required
				/></span
			>
		</label>
	{/if}
</fieldset>
{#if filters.kind !== 'worlds'}
	{#if filters.kind === 'lore'}<p class="m-field__help">Search public page titles.</p>{/if}
	{#each [['by', filters.kind === 'lore' ? 'Published by' : 'Written by', 'alternate_email', '@handle or DID', filters.by], ['character', 'Speaking as', 'theater_comedy', 'Character name', filters.character]] as [name, label, icon, placeholder, value] (name)}
		{#if name !== 'character' || filters.kind !== 'lore'}
			<label class="m-field__root">
				<span class="m-field__label">{label}</span>
				<span class="m-input__root">
					<span class="m-input__addon" data-side="start" aria-hidden="true"
						><span class="m-icon">{icon}</span></span
					>
					<input
						class="m-input__control"
						{name}
						{value}
						{placeholder}
						maxlength={name === 'by' ? 2048 : 640}
					/>
				</span>
			</label>
		{/if}
	{/each}
	{#if filters.kind !== 'lore'}
		<div class="m-field__root">
			<span class="m-field__label" id="lanes">Posts</span>
			<div class="row">
				<div class="m-lanes__root" data-value={lane} role="group" aria-labelledby="lanes">
					<button
						class="m-lanes__item"
						type="button"
						aria-pressed={lane !== 'ooc'}
						data-lane="ic"
						aria-label="In character"
						title="In character"
						onclick={() => toggle('ic')}
						><span class="m-icon" aria-hidden="true">theater_comedy</span></button
					>
					<button
						class="m-lanes__item"
						type="button"
						aria-pressed={lane !== 'ic'}
						data-lane="ooc"
						aria-label="Out of character"
						title="Out of character"
						onclick={() => toggle('ooc')}
						><span class="m-icon" aria-hidden="true">chat</span></button
					>
				</div>
				<span aria-live="polite"
					>{lane === 'ic'
						? 'In character only'
						: lane === 'ooc'
							? 'Out of character only'
							: 'In and out of character'}</span
				>
				{#if lane !== 'both'}<input type="hidden" name="lane" value={lane} />{/if}
			</div>
		</div>
	{/if}
	<div class="dates">
		<label class="m-field__root">
			<span class="m-field__label">From</span>
			<span class="m-input__root"
				><input type="date" class="m-input__control" name="from" max={to} bind:value={from} /></span
			>
		</label>
		<label class="m-field__root">
			<span class="m-field__label">To</span>
			<span class="m-input__root"
				><input type="date" class="m-input__control" name="to" min={from} bind:value={to} /></span
			>
		</label>
	</div>
{/if}
<LanguagePicker
	label="Language"
	placeholder="Any language"
	bind:value={languages}
	pid="search-lang"
/>
{#if languages.length}<input type="hidden" name="language" value={languages.join(',')} />{/if}
<Tags label="Genre" bind:values={genres} />
{#if genres?.length}<input type="hidden" name="genre" value={genres.join(',')} />{/if}
<fieldset class="m-fieldset__root">
	<legend class="m-fieldset__legend">Options</legend>
	<label class="m-checkbox__root">
		<input
			class="m-checkbox__control"
			type="checkbox"
			name="exact"
			checked={filters.exact}
			value="true"
		/>
		<span class="m-checkbox__label">Exact phrase</span>
	</label>
	{#if filters.kind !== 'worlds' && filters.kind !== 'lore'}
		<label class="m-checkbox__root">
			<input class="m-checkbox__control" type="checkbox" bind:checked={archived} />
			<span class="m-checkbox__label">Include archived scenes</span>
		</label>
		{#if !archived}<input type="hidden" name="archived" value="false" />{/if}
		<label class="m-checkbox__root">
			<input
				class="m-checkbox__control"
				type="checkbox"
				name="spoilers"
				checked={filters.spoilers}
				value="true"
			/>
			<span class="m-checkbox__label">Search inside spoilers</span>
		</label>
	{/if}
</fieldset>
<button type="submit" class="m-button m-button--variant_tonal">Apply filters</button>
<details class="m-accordion__item">
	<summary class="m-accordion__trigger"
		><span class="m-accordion__title">Search operators</span><span
			class="m-icon m-accordion__indicator"
			aria-hidden="true">expand_more</span
		></summary
	>
	<dl>
		<dt>"exact words"</dt>
		<dd>Exact phrase</dd>
		<dt>world:@handle</dt>
		<dd>One public World</dd>
		<dt>by:@handle</dt>
		<dd>Account</dd>
		<dt>as:"Full name"</dt>
		<dd>Character</dd>
		<dt>lane:ic</dt>
		<dd>In character</dd>
		<dt>lane:ooc</dt>
		<dd>Out of character</dd>
	</dl>
</details>

<style>
	.row {
		display: flex;
		align-items: center;
		gap: 12px;
		color: var(--ink-muted);
	}
	h2 {
		font: 600 15px/20px var(--font-ui);
		margin-right: auto;
		color: var(--ink);
	}
	fieldset {
		display: flex;
		flex-direction: column;
		gap: 10px;
		margin: 0;
		min-width: 0;
	}
	select {
		width: 100%;
		text-overflow: ellipsis;
		display: block;
	}
	.dates {
		display: grid;
		grid-template-columns: repeat(auto-fit, minmax(min(138px, 100%), 1fr));
		gap: 10px;
	}
	input[type='date'] {
		padding-inline: 8px;
		min-width: 0;
	}
	summary.m-accordion__trigger {
		padding-inline: 0;
	}
	dl {
		display: grid;
		grid-template-columns: auto minmax(0, 1fr);
		gap: 10px;
		font: 400 13px/18px var(--font-ui);
		color: var(--ink-muted);
	}
	dt {
		font: 400 13px/18px var(--font-mono);
		color: var(--ink);
	}
</style>
