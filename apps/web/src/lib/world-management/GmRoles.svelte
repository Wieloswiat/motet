<script module lang="ts">
	const choices = [
		{
			key: 'scenes',
			label: 'Scenes',
			detail:
				'Open and close scenes, change casts even in closed private scenes, assign turns, schedule sessions and manage member announcements.'
		},
		{
			key: 'characters',
			label: 'Characters',
			detail: 'Review character requests for the cast, including pending requests.'
		},
		{
			key: 'lore',
			label: 'Lore',
			detail:
				'Edit Lore and campaign entries. Read and edit existing and future GM notes. They can remove other players’ journals but can’t rewrite them.'
		},
		{
			key: 'moderation',
			label: 'Moderation',
			detail:
				'Suspend or reinstate play for other players, not co-GMs. No access to reports sent to Motet.'
		}
	];

	export function sameDuties(a: string[], b: string[]) {
		return a.length === b.length && a.every((duty, i) => duty === b[i]);
	}

	export function describe(duties: string[]) {
		return choices.flatMap(({ key, label }) => (duties.includes(key) ? [label] : [])).join(' · ');
	}
</script>

<script lang="ts">
	import { onMount } from 'svelte';
	import type { at_motet_pilot_play_gmroles as api } from '@motet/lexicons';
	import { playerLabels } from '#lib/components/players.js';

	let {
		actor,
		candidates,
		archived,
		save
	}: {
		actor: string;
		candidates: api.Entry[];
		archived: boolean;
		save: (player: api.Entry, duties: string[]) => void;
	} = $props();

	let labels = $state.raw<Map<string, string>>();
	let selected = $state('');
	let checked = $state<string[]>([]);
	let confirming = $state(false);
	const appointed = $derived(candidates.filter(({ duties }) => duties.length));
	const eligible = $derived(archived ? appointed : candidates);
	const player = $derived(eligible.find(({ member }) => member === selected));
	const next = $derived(choices.map(({ key }) => key).filter((key) => checked.includes(key)));

	onMount(() => {
		const controller = new AbortController();
		const { signal } = controller;
		void playerLabels(
			actor,
			eligible.map(({ member }) => member),
			signal
		).then((hints) => {
			if (!signal.aborted) labels = hints;
		});

		return () => controller.abort();
	});

	function choose(did: string) {
		selected = did;
		confirming = false;
		checked = archived ? [] : [...(player?.duties ?? [])];
	}
</script>

<section aria-label="Co-GMs">
	<h3>Co-GMs · {appointed.length}</h3>
	<p class="m-field__help">
		Only the owner can change World settings, invite players or assign duties. Reviewing
		applications is a separate appointment.
	</p>
	{#each appointed as { member, duties } (member)}
		<div class="row">
			<div>
				{#if labels?.has(member)}<strong>@{labels.get(member)}</strong>{/if}
				<bdi>{member}</bdi>
				<p class="m-field__help">{describe(duties)}</p>
			</div>
			<button
				class="m-button m-button--variant_text m-button--size_sm"
				type="button"
				onclick={() => choose(member)}>{archived ? 'Revoke' : 'Edit duties'}</button
			>
		</div>
	{/each}
	{#if archived}
		<p>While the World is archived, you can only revoke all duties.</p>
	{:else if candidates.length}
		<label class="m-field__root"
			><span class="m-field__label">Choose a member</span>
			<select
				value={selected}
				onchange={(event) => choose(event.currentTarget.value)}
				autocomplete="off"
			>
				<option value="">Select a player</option>
				{#each candidates as { member } (member)}
					<option value={member}
						>{labels?.has(member) ? `@${labels.get(member)} · ` : ''}{member}</option
					>
				{/each}
			</select>
		</label>
	{:else}
		<p>No eligible members yet. Players must join before you can appoint them.</p>
	{/if}
	{#if player}
		{@const target = player}
		{#if !archived && !confirming}
			<fieldset>
				<legend>Duties for <bdi>{target.member}</bdi></legend>
				{#each choices as choice (choice.key)}
					<label class="choice"
						><input type="checkbox" bind:group={checked} value={choice.key} />
						<span>{choice.label}<span class="m-field__help">{choice.detail}</span></span>
					</label>
				{/each}
			</fieldset>
			<div class="actions">
				<button
					class="m-button m-button--variant_filled"
					type="button"
					disabled={sameDuties(next, target.duties)}
					onclick={() => (confirming = true)}>Review changes</button
				>
				{#if target.duties.length}
					<button
						class="m-button m-button--variant_text"
						type="button"
						onclick={() => {
							checked = [];
							confirming = true;
						}}>Revoke all duties</button
					>
				{/if}
			</div>
		{:else}
			<p>
				{next.length ? 'Set these duties for' : 'Revoke all GM duties for'}
				<bdi>{target.member}</bdi>?
			</p>
			<p>They stay a member.</p>
			{#each choices as choice (choice.key)}
				{#if next.includes(choice.key)}
					<p><strong>{choice.label}</strong> · {choice.detail}</p>
				{/if}
			{/each}
			<div class="actions">
				<button
					class="m-button m-button--variant_filled"
					type="button"
					onclick={() => save(target, next)}
					>{next.length ? 'Confirm duties' : 'Confirm revocation'}</button
				>
				<button
					class="m-button m-button--variant_text"
					type="button"
					onclick={() => choose(archived ? '' : selected)}>Cancel</button
				>
			</div>
		{/if}
	{/if}
</section>

<style>
	section {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 16px;
	}
	.row,
	.actions,
	.choice {
		display: flex;
		gap: 10px;
		align-items: center;
	}
	.row,
	.actions {
		flex-wrap: wrap;
	}
	.row {
		padding-bottom: 12px;
		border-bottom: 1px solid var(--line);
	}
	.row div {
		flex: 1 1 17rem;
		min-width: 0;
	}
	.choice {
		padding-block: 8px;
		cursor: pointer;
	}
	.choice span,
	.row strong {
		display: block;
	}
	fieldset {
		min-width: 0;
	}
	select {
		width: 100%;
		min-width: 0;
		font: inherit;
		border: 1px solid var(--line-strong);
		color: var(--ink);
		background: var(--surface-raised);
		padding: 8px;
		min-height: var(--control-h);
		border-radius: var(--radius-control);
	}
</style>
