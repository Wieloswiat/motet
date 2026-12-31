<script lang="ts">
	import { tick } from 'svelte';
	import type { XrpcError } from '#lib/api.js';
	import { playerDid } from '#lib/components/players.js';
	import AccountPicker from '#lib/components/AccountPicker.svelte';
	import CastMembers from './CastMembers.svelte';

	let {
		actor,
		publicWorld,
		privateScene,
		opener,
		reorderable = false,
		fixedOpener = false,
		concealed = false,
		label = 'Add cast member',
		cast = $bindable(),
		name,
		disabled
	}: {
		actor: string;
		publicWorld?: string;
		privateScene?: { world: string; onfailure: (error?: XrpcError) => void; onArchive: () => void };
		opener?: string;
		reorderable?: boolean;
		fixedOpener?: boolean;
		concealed?: boolean;
		label?: string;
		cast: string[];
		name?: (did: string) => string;
		disabled: boolean;
	} = $props();

	let handles = $state<Record<string, string>>({});
	const fieldId = $props.id();
	let input = $state('');
	let did = $state('');
	let handle = $state('');
	let issue = $state('');

	let announcement = $state('');
	const firstMovable = $derived(fixedOpener ? 1 : 0);

	$effect(() => {
		if (privateScene && concealed) {
			handles = {};
			announcement = '';
		}
	});

	async function move(button: HTMLButtonElement, index: number, to: number, player: string) {
		if (disabled || !reorderable || index < firstMovable || to < firstMovable || to >= cast.length)
			return;
		const next = cast.slice();
		next.splice(to, 0, ...next.splice(index, 1));
		cast = next;
		announcement = `${player} is now ${to + 1} of ${cast.length}.`;
		// The pressed arrow can become disabled at the head or tail of the order.
		await tick();

		if (button.disabled)
			button.parentElement?.querySelector<HTMLButtonElement>('button:enabled')?.focus();
		else button.focus();
	}

	function add(player: string, playerHandle?: string) {
		if (disabled) return false;
		issue = '';

		if (player === (opener ?? actor) || cast.includes(player))
			issue = 'That player is already in the cast.';
		else if (cast.length >= 100) issue = 'A scene can have at most 100 cast members.';

		if (issue) return false;

		if (playerHandle) handles[player] = `@${playerHandle}`;
		cast = [...cast, player];

		return true;
	}

	export function hasEntry() {
		return !!input.trim();
	}

	// A form submission with a player still in the picker must not silently omit them.
	export function includePlayer(): boolean {
		issue = '';

		if (!input.trim()) return true;

		if (privateScene) {
			if (!playerDid(input.trim())) {
				issue = 'Enter a player DID or clear the field.';

				return false;
			}

			did = input.trim();
		}

		if (!did) {
			issue = 'Choose a player first, or clear the field.';

			return false;
		}

		if (!add(did, handle)) return false;
		input = '';
		did = '';
		handle = '';

		return true;
	}
</script>

{#if !concealed}
	<ul class:ordered={reorderable}>
		{#each cast as member, index (member)}
			{@const player = handles[member] ?? name?.(member) ?? (member === actor ? 'You' : member)}
			<li>
				{#if reorderable}<span class="rank">{index + 1}</span>{/if}
				{#if player === member || player === 'You'}
					<bdi>{player}</bdi>
				{:else}
					<details><summary><bdi>{player}</bdi></summary><bdi>{member}</bdi></details>
				{/if}
				{#if member === (opener ?? actor)}
					<span class="m-field__help">Opener</span>
				{:else}
					<button
						class="m-button m-button--variant_text m-button--size_sm"
						type="button"
						{disabled}
						aria-label={`Remove ${player} from cast`}
						onclick={() => {
							cast = cast.filter((selected) => selected !== member);
							delete handles[member];
							issue = '';
						}}>Remove</button
					>
				{/if}
				{#if reorderable && index >= firstMovable && cast.length > firstMovable + 1}
					<span class="moves">
						<button
							class="m-icon-button m-icon-button--variant_standard m-icon-button--size_sm"
							type="button"
							aria-label={`Move ${player} up`}
							disabled={disabled || index === firstMovable}
							onclick={(event) => move(event.currentTarget, index, index - 1, player)}
						>
							<span class="m-icon" aria-hidden="true">arrow_upward</span>
						</button>
						<button
							class="m-icon-button m-icon-button--variant_standard m-icon-button--size_sm"
							type="button"
							aria-label={`Move ${player} down`}
							disabled={disabled || index === cast.length - 1}
							onclick={(event) => move(event.currentTarget, index, index + 1, player)}
						>
							<span class="m-icon" aria-hidden="true">arrow_downward</span>
						</button>
					</span>
				{/if}
			</li>
		{/each}
	</ul>
	{#if reorderable}<span aria-live="polite" class="m-visually-hidden">{announcement}</span>{/if}
	{#if privateScene}
		<!-- A private cast entry never becomes a search query. -->
		<div class="m-field__root">
			<label class="m-field__label" for={fieldId}>{label}</label>
			<div class="m-input__root">
				<input
					id={fieldId}
					class="m-input__control"
					bind:value={input}
					autocomplete="off"
					autocapitalize="none"
					spellcheck="false"
					maxlength="512"
					placeholder="did:plc:…"
					{disabled}
				/>
			</div>
		</div>
	{:else}
		<AccountPicker {actor} {label} bind:input bind:did bind:handle {disabled} />
	{/if}
	{#if issue}<p role="alert">{issue}</p>{/if}
	<button
		type="button"
		class="m-button m-button--variant_outline m-button--size_sm"
		disabled={disabled || !input.trim()}
		onclick={includePlayer}>Add to cast</button
	>

	{@const world = privateScene?.world ?? publicWorld}
	{#if world && !disabled && cast.length < 100}
		{#key `${actor}/${world}`}
			<CastMembers {actor} {world} {cast} {add} {privateScene} />
		{/key}
	{/if}
{/if}

<style>
	input {
		font-size: 16px;
	}
	ul {
		display: grid;
		gap: 4px;
		list-style: none;
		margin: 0;
		padding: 0;
	}
	li {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 8px;
		padding-block: 4px;
		font-size: 14px;
		border-bottom: 1px solid var(--line);
	}
	.ordered li {
		display: grid;
		grid-template-columns: auto minmax(0, 1fr) auto;
		gap: 2px 8px;
	}
	.rank {
		grid-row: 1 / span 2;
		color: var(--ink-muted);
		font: var(--text-ui-label);
	}
	.moves {
		display: flex;
		grid-column: 3;
		grid-row: 1 / span 2;
	}
	.ordered li > button {
		margin-inline-start: -8px;
	}
	details,
	bdi {
		overflow-wrap: anywhere;
		min-width: 0;
	}
	summary {
		cursor: pointer;
	}
	details > bdi {
		font-size: 13px;
		color: var(--ink-muted);
		user-select: all;
	}
	[role='alert'] {
		color: var(--danger-ink);
	}
	button {
		justify-self: start;
	}
</style>
