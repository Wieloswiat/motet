<script lang="ts">
	import AccountPicker from '#lib/components/AccountPicker.svelte';

	let {
		actor,
		opener,
		label = 'Add cast member',
		cast = $bindable(),
		name,
		disabled
	}: {
		actor: string;
		opener?: string;
		label?: string;
		cast: string[];
		name?: (did: string) => string;
		disabled: boolean;
	} = $props();

	let handles = $state<Record<string, string>>({});
	let input = $state('');
	let did = $state('');
	let handle = $state('');
	let issue = $state('');

	// A form submission with a player still in the picker must not silently omit them.
	export function includePlayer(): boolean {
		issue = '';

		if (!input.trim()) return true;

		if (!did) issue = 'Choose a player first, or clear the field.';
		else if (did === (opener ?? actor) || cast.includes(did))
			issue = 'That player is already in the cast.';
		else if (cast.length >= 100) issue = 'A scene can have at most 100 cast members.';

		if (issue) return false;

		if (handle) handles[did] = `@${handle}`;
		cast = [...cast, did];
		input = '';
		did = '';
		handle = '';

		return true;
	}
</script>

<ul>
	{#each cast as member (member)}
		{@const player = handles[member] ?? name?.(member) ?? (member === actor ? 'You' : member)}
		<li>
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
						issue = '';
					}}>Remove</button
				>
			{/if}
		</li>
	{/each}
</ul>
<AccountPicker {actor} {label} bind:input bind:did bind:handle {disabled} />
{#if issue}<p role="alert">{issue}</p>{/if}
<button
	type="button"
	class="m-button m-button--variant_outline m-button--size_sm"
	disabled={disabled || !input.trim()}
	onclick={includePlayer}>Add to cast</button
>

<style>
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
