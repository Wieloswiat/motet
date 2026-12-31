<script lang="ts">
	import type { XrpcError } from '#lib/api.js';
	import CastPicker from '../CastPicker.svelte';
	import CharacterList from '../CharacterList.svelte';
	import type { CastChoice } from '../characters.js';
	import type { Draft } from './edit.js';

	let {
		draft = $bindable(),
		concealed,
		disabled,
		stale = $bindable(),
		onfailure,
		onArchive,
		name
	}: {
		draft: Draft;
		concealed: boolean;
		disabled: boolean;
		stale: string[];
		onfailure: (error?: XrpcError) => void;
		onArchive: () => void;
		name: (did: string) => string;
	} = $props();

	let picker = $state<CastPicker>();
	let choosing = $state(false);
	let issue = $state('');
	const roles = $derived([...draft.retained, ...draft.added]);
	const locked = $derived(concealed || disabled);

	export function hasEntry() {
		return !!picker?.hasEntry();
	}

	export function includePlayer() {
		return picker?.includePlayer();
	}

	function updateCast(cast: string[]) {
		if (locked) return;
		draft = {
			...draft,
			cast,
			retained: draft.retained.filter(({ author }) => cast.includes(author)),
			added: draft.added.filter(({ author }) => cast.includes(author))
		};
		stale = stale.filter((id) => draft.added.some((role) => role.id === id));
		issue = '';
	}

	function remove(id: string) {
		if (locked) return;
		draft = {
			...draft,
			retained: draft.retained.filter((role) => role.id !== id),
			added: draft.added.filter((role) => role.id !== id)
		};
		stale = stale.filter((key) => key !== id);
		issue = '';
	}

	function assign(choice: CastChoice) {
		if (locked) return;
		issue = '';
		const join = !draft.cast.includes(choice.author);
		const index = draft.added.findIndex(({ id }) => id === choice.id);

		if (index !== -1 && draft.added[index].author !== choice.author) return;

		if ((index === -1 && roles.length >= 100) || (join && draft.cast.length >= 100)) {
			issue = 'A scene can have at most 100 players and 100 characters.';

			return;
		}

		// Restoring a removed assignment keeps the byline, even after the sheet was renamed.
		const existing = draft.base.memberRoles.find(({ id }) => id === choice.id);
		stale = stale.filter((id) => id !== choice.id);
		const cast = join ? [...draft.cast, choice.author] : draft.cast;

		if (existing) {
			if (existing.author !== choice.author || draft.retained.includes(existing)) return;
			draft = { ...draft, cast, retained: [...draft.retained, existing] };
		} else {
			const added = index === -1 ? [...draft.added, choice] : draft.added.with(index, choice);
			draft = { ...draft, cast, added };
		}
	}
</script>

{#if !concealed}
	<h3>Players · {draft.cast.length}</h3>
	<p class="m-field__help">
		All World members can read. Only current members in the cast can post. Removing a player removes
		their assignments, not their posts.
	</p>
	{#if draft.base.turnDays}
		<p class="m-field__help">
			Move players to change turn order. Allow {draft.base.turnDays} days per turn.
		</p>
	{/if}
{/if}
<CastPicker
	bind:this={picker}
	actor={draft.base.actor}
	privateScene={{ world: draft.base.world, onfailure, onArchive }}
	opener={draft.base.opener}
	reorderable={!!draft.base.turnDays}
	{concealed}
	{name}
	label="Add by player DID"
	bind:cast={() => draft.cast, updateCast}
	disabled={locked}
/>
{#if !concealed}
	<h3>Characters · {roles.length}</h3>
	<p class="m-field__help">
		Assigning a character adds their player. Removing a character keeps the player. Past bylines
		stay the same.
	</p>
	{#if roles.length}
		<ul aria-label="Assigned characters">
			{#each roles as role, index (role.id)}
				{@const label = stale.includes(role.id) ? 'Changed or unavailable' : role.name}
				<li>
					<div>
						<strong><bdi>{label}</bdi></strong>
						<span class="m-field__help"
							>{index < draft.retained.length ? 'Assigned' : 'New'} ·
							<bdi>{name(role.author)}</bdi></span
						>
					</div>
					<button
						type="button"
						class="m-button m-button--variant_text m-button--size_sm"
						aria-label={`Remove ${label} from ${name(role.author)}`}
						{disabled}
						onclick={() => remove(role.id)}>Remove</button
					>
				</li>
			{/each}
		</ul>
	{/if}
	<button
		type="button"
		class="m-button m-button--variant_outline m-button--size_sm"
		aria-expanded={choosing}
		onclick={() => (choosing = !choosing)}
		{disabled}
	>
		{choosing ? 'Hide characters' : 'Choose characters'}
	</button>
	{#if choosing && !disabled}
		<p class="m-field__help">If this World requires approval, choose approved characters.</p>
		<CharacterList
			actor={draft.base.actor}
			world={draft.base.world}
			{disabled}
			selected={draft.added}
			retained={draft.retained}
			onselect={assign}
			onfailure={(_message, _renew, error) => onfailure(error)}
			{onArchive}
		/>
	{/if}
	{#if issue}<p role="alert">{issue}</p>{/if}
{/if}

<style>
	h3 {
		font: 600 16px/24px var(--font-ui);
		margin: 8px 0 0;
	}
	p,
	ul {
		margin: 0;
		padding: 0;
	}
	li {
		display: flex;
		gap: 8px;
		align-items: center;
		justify-content: space-between;
		padding-block: 6px;
		border-bottom: 1px solid var(--line);
	}
	li div {
		min-width: 0;
		overflow-wrap: anywhere;
	}
	li span {
		display: block;
	}
	button {
		justify-self: start;
	}
</style>
