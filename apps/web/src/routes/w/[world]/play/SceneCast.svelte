<script lang="ts">
	import CastPicker from '#lib/member-play/CastPicker.svelte';
	import { readerFilters } from '#lib/moderation/reading.js';
	import { characterLabel, visibleCharacter, type CastCharacter } from './records.js';
	import CharacterPicker from './new/CharacterPicker.svelte';

	let {
		actor,
		world,
		opener,
		reorderable = false,
		cast = $bindable(),
		characters = $bindable(),
		name,
		disabled,
		characterCast,
		getFilters = readerFilters(),
		onbrowse
	}: {
		actor: string;
		world?: string;
		opener?: string;
		reorderable?: boolean;
		cast: string[];
		characters: CastCharacter[];
		name: (did: string) => string;
		disabled: boolean;
		characterCast?: boolean;
		getFilters?: ReturnType<typeof readerFilters>;
		onbrowse?: () => void;
	} = $props();

	const limit = 100;
	const filters = $derived(getFilters() ?? undefined);
	let picker = $state<CastPicker>();
	let handles = $state<Record<string, string>>({});

	function label(did: string) {
		return handles[did] ?? name(did);
	}

	function add(role: CastCharacter, handle?: string) {
		if (disabled || characters.length >= limit || characters.some(({ uri }) => uri === role.uri))
			return;

		if (!cast.includes(role.author)) {
			if (cast.length >= limit) return;
			cast = [...cast, role.author];
		}

		if (handle) handles[role.author] = `@${handle}`;
		characters = [...characters, role];
	}

	function update(players: string[]) {
		if (players.length < cast.length) {
			const remaining = new Set(players);
			characters = characters.filter(({ author }) => remaining.has(author));

			for (const did of cast) if (!remaining.has(did)) delete handles[did];
		}

		cast = players;
	}

	export function includePlayer() {
		return picker?.includePlayer();
	}
</script>

{#if characterCast !== false}
	<div class="m-field__label">Assigned characters · {characters.length}</div>
	<p class="m-field__help">
		Adding a character includes their player. Players with assignments use one of them for
		in-character posts.
	</p>
	{#if characters.length}
		<div class="roles" role="group" aria-label="Assigned characters">
			{#each characters as role (role.uri)}
				{@const title = visibleCharacter(role, actor, filters)
					? characterLabel(role)
					: 'Hidden character'}
				<button
					class="role"
					type="button"
					{disabled}
					aria-label={`Remove ${title} from ${label(role.author)}`}
					onclick={() => (characters = characters.filter(({ uri }) => uri !== role.uri))}
				>
					<span
						><strong><bdi>{title}</bdi></strong><small><bdi>{label(role.author)}</bdi></small></span
					>
					<span class="m-icon" aria-hidden="true">close</span>
				</button>
			{/each}
		</div>
	{/if}
	{#if characters.length >= limit}
		<p role="status">All {limit} character slots are taken. Remove one to add another.</p>
	{:else if world}
		<CharacterPicker
			{filters}
			{onbrowse}
			{world}
			{actor}
			{cast}
			{limit}
			{characters}
			{add}
			{disabled}
			{characterCast}
		/>
	{/if}
{:else}
	<p class="m-field__help">This World doesn’t support character assignments.</p>
{/if}
<div class="m-field__label players">Players · {cast.length}</div>
<CastPicker
	{actor}
	publicWorld={world}
	{opener}
	{reorderable}
	bind:this={picker}
	bind:cast={() => cast, update}
	name={label}
	{disabled}
/>

<style>
	p {
		margin: 0;
	}
	.players {
		margin-top: 8px;
	}
	.roles {
		display: flex;
		flex-wrap: wrap;
		gap: 8px;
	}
	.role {
		display: grid;
		grid-template-columns: minmax(0, 1fr) auto;
		align-items: center;
		gap: 8px;
		max-width: 100%;
		padding: 6px 10px;
		border: 1px solid var(--line);
		border-radius: var(--radius-control);
		color: var(--ink);
		font: var(--text-ui-body);
		text-align: start;
		overflow-wrap: anywhere;
		background: var(--surface-quiet);
		cursor: pointer;
	}
	.role:disabled {
		cursor: default;
		opacity: 0.65;
	}
	.role:enabled:hover {
		border-color: var(--accent);
	}
	small {
		display: block;
		color: var(--ink-muted);
	}
</style>
