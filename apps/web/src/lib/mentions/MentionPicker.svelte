<script lang="ts">
	import { SvelteMap } from 'svelte/reactivity';
	import { activeReader } from '#lib/inbox/resource.svelte.js';
	import type { Filters } from '#lib/moderation/api.js';
	import { visibility } from '#lib/moderation/reading.js';

	let {
		author,
		cast,
		name,
		filters,
		disabled = false,
		mentions = $bindable([])
	}: {
		author: string;
		cast?: string[];
		name?: (did: string) => string;
		filters?: Filters;
		disabled?: boolean;
		mentions?: string[];
	} = $props();

	const limit = 8;
	const active = activeReader(() => author);

	const choices = $derived.by(() => {
		const players = new SvelteMap<string, string | undefined>();

		if (!active() || !filters || !cast?.includes(author)) return players;

		for (const did of cast) {
			if (did === author) continue;
			const label = name?.(did);
			const text = label ? `${label} ${did}` : did;

			if (visibility(filters, { author: did, text }) === 'show') players.set(did, label);
		}

		return players;
	});

	// Never keep a recipient the writer can no longer see or remove.
	$effect.pre(() => {
		if (mentions.some((did) => !choices.has(did)))
			mentions = mentions.filter((did) => choices.has(did));
	});

	function toggle(did: string) {
		if (disabled || !choices.has(did)) return;

		if (mentions.includes(did)) mentions = mentions.filter((id) => id !== did);
		else if (mentions.length < limit) mentions = [...mentions, did];
	}
</script>

{#if choices.size}
	<details>
		<summary>
			Mention players
			{#if mentions.length}<span class="m-count">{mentions.length} of {limit}</span>{/if}
		</summary>
		<p class="m-field__help">
			Choose up to {limit} players. Mentions are public and aren’t saved in drafts. Only players who opt
			in get a mention alert. Links alone don’t notify anyone.
		</p>
		<fieldset {disabled}>
			<legend class="m-visually-hidden">Players to mention</legend>
			{#each choices as [did, label] (did)}
				{@const checked = mentions.includes(did)}
				<label>
					<input
						type="checkbox"
						{checked}
						disabled={!checked && mentions.length >= limit}
						onchange={() => toggle(did)}
					/>
					<span>
						{#if label}<bdi>{label}</bdi>{/if}
						<bdi class:m-field__help={!!label}>{did}</bdi>
					</span>
				</label>
			{/each}
		</fieldset>
	</details>
{/if}

<style>
	details {
		min-width: 0;
		font: 500 0.875rem/1.45 var(--font-ui);
	}
	summary {
		cursor: pointer;
		padding-block: 0.5rem;
		color: var(--accent-ink);
	}
	p {
		margin: 0 0 0.5rem;
	}
	fieldset {
		min-width: 0;
		max-height: 14rem;
		overflow: auto;
		overscroll-behavior: contain;
		padding: 0;
		margin: 0;
		border: 0;
	}
	label {
		display: flex;
		align-items: center;
		gap: 0.75rem;
		padding-block: 0.5rem;
		overflow-wrap: anywhere;
	}
	bdi {
		display: block;
	}
	input {
		flex: none;
		accent-color: var(--accent);
	}
</style>
