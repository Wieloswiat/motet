<script lang="ts">
	import { onMount, untrack } from 'svelte';
	import DiceNotation from '#lib/components/DiceNotation.svelte';
	import { notation, rollHelp, rollRequest } from '#lib/components/dice.js';
	import { playerLabels } from '#lib/components/players.js';
	import type { Filters } from '#lib/moderation/api.js';
	import { visibility } from '#lib/moderation/reading.js';
	import type { Change, Status } from './api.js';

	let {
		status,
		safety,
		initial,
		playerName,
		disabled,
		change
	}: {
		status: Status;
		safety: Filters;
		initial?: string;
		playerName?: (did: string) => string;
		disabled: boolean;
		change: (action: Change) => void;
	} = $props();

	const players = $derived(status.players ?? []);
	const cards = $derived(status.cards ?? []);
	let handles = $state.raw<Map<string, string>>();
	let target = $state(untrack(() => (initial && players.includes(initial) ? initial : '')));
	let card = $state('');
	const grant = $derived(status.grants.find((entry) => entry.controller === target));
	const prompt = $derived(status.prompts.find((entry) => entry.target === target));

	// Only local labels for the returned DIDs. Never search by a private name.
	onMount(() => {
		if (playerName) return;
		const request = new AbortController();
		void playerLabels(
			status.actor,
			players.filter((did) => did !== status.actor),
			request.signal
		).then((labels) => {
			if (!request.signal.aborted) handles = labels;
		});

		return () => request.abort();
	});

	function label(did: string) {
		if (did === status.actor) return 'You';
		const handle = handles?.get(did);
		const name = playerName?.(did) ?? (handle && `@${handle}`);

		return name && name !== did && visibility(safety, { author: did, text: name }) === 'show'
			? name
			: did;
	}

	function summary(did: string) {
		const npc = status.canAssign && status.grants.some((entry) => entry.controller === did);
		const pending = status.canAsk && status.prompts.some((entry) => entry.target === did);

		return `${label(did)}${npc ? ' · NPC' : ''}${pending ? ' · Roll requested' : ''}`;
	}

	let count = $state('1');
	let sides = $state('20');
	let modifier = $state('0');

	const roll = $derived(
		rollRequest({ count: integer(count), sides: integer(sides), modifier: integer(modifier) })
	);

	function integer(value: string) {
		return /^[+-]?\d+$/.test(value) ? Number(value) : undefined;
	}

	// These controls sit inside the post form. An unfinished request must
	// neither block the writer’s own post nor submit it on Enter.
	function edit(event: KeyboardEvent) {
		if (event.key === 'Enter') event.preventDefault();
	}
</script>

{#if players.length}
	<fieldset {disabled}>
		<legend>Manage this scene</legend>
		<label class="m-field__label"
			>Cast player
			<select
				class="m-field__control"
				autocomplete="off"
				bind:value={target}
				onchange={() => (card = '')}
			>
				<option value="">Choose a player</option>
				{#each players as did (did)}
					<option value={did}>{summary(did)}</option>
				{/each}
			</select>
		</label>
		{#if target}
			{#if target !== status.actor}<p class="m-field__help"><bdi>{target}</bdi></p>{/if}
			{#if status.canAssign}
				{#if grant}
					<div class="row">
						<p>Assigned NPC: <bdi>{grant.name}</bdi></p>
						<button
							class="m-button m-button--variant_text m-button--tone_danger m-button--size_sm"
							type="button"
							onclick={() => change({ action: 'revoke', target })}>Revoke NPC</button
						>
					</div>
				{/if}
				{#if cards.length}
					<div class="row">
						<label class="m-field__label"
							>Approved NPC
							<select class="m-field__control" autocomplete="off" bind:value={card}>
								<option value="">Choose your character</option>
								{#each cards as option (option.card)}
									{@const duplicate = cards.some(
										(other) => other.card !== option.card && other.name === option.name
									)}
									<option value={option.card}
										>{option.name}{duplicate ? ` · ${option.card}` : ''}</option
									>
								{/each}
							</select>
						</label>
						<button
							class="m-button m-button--variant_outline m-button--size_sm"
							type="button"
							disabled={!card || card === grant?.card}
							onclick={() => change({ action: 'assign', target, card })}
							>{grant ? 'Replace NPC' : 'Assign NPC'}</button
						>
					</div>
				{:else}
					<p class="m-field__help">
						Only your approved characters can be NPCs. None are available.
					</p>
				{/if}
			{/if}
			{#if status.canAsk}
				{#if prompt}
					<div class="row">
						<p>Requested roll: <strong>{notation(prompt.roll)}</strong></p>
						<button
							class="m-button m-button--variant_text m-button--tone_danger m-button--size_sm"
							type="button"
							onclick={() => change({ action: 'cancel', target })}>Cancel request</button
						>
					</div>
				{/if}
				<div class="row dice">
					<label class="m-field__label"
						>Dice to request
						<input
							class="m-field__control"
							autocomplete="off"
							inputmode="numeric"
							bind:value={count}
							onkeydown={edit}
						/>
					</label>
					<label class="m-field__label"
						>Sides per die
						<input
							class="m-field__control"
							autocomplete="off"
							inputmode="numeric"
							bind:value={sides}
							onkeydown={edit}
						/>
					</label>
					<label class="m-field__label"
						>Add to roll
						<input
							class="m-field__control"
							autocomplete="off"
							bind:value={modifier}
							onkeydown={edit}
						/>
					</label>
				</div>
				<div class="row">
					<DiceNotation
						label="Type requested dice"
						current={roll}
						{disabled}
						apply={(next) => {
							count = String(next.count);
							sides = String(next.sides);
							modifier = String(next.modifier);
						}}
					/>
					<button
						class="m-button m-button--variant_outline m-button--size_sm"
						type="button"
						disabled={!roll}
						onclick={() => roll && change({ action: 'ask', target, roll })}
						>{prompt ? 'Replace request' : 'Request roll'}</button
					>
					<p class="m-field__help" aria-live="polite">
						{roll ? `${notation(roll)} · The player can decline.` : rollHelp}
					</p>
				</div>
			{/if}
		{/if}
	</fieldset>
{:else}
	<p class="m-field__help">No cast players are available.</p>
{/if}

<style>
	fieldset,
	label {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 8px;
		min-width: 0;
		padding: 0;
		border: 0;
		margin: 0;
	}
	legend {
		font: var(--text-ui-title);
		padding: 8px 0;
	}
	.row {
		display: flex;
		flex-wrap: wrap;
		align-items: end;
		gap: 8px;
	}
	label {
		flex: 1 1 12rem;
		gap: 4px;
	}
	.dice label {
		flex-basis: 7rem;
	}
	input,
	select {
		min-width: 0;
		width: 100%;
	}
	p {
		margin: 0;
		align-self: center;
	}
</style>
