<script lang="ts">
	import type { Draft } from './edit.js';

	let {
		draft,
		label,
		name,
		stale = []
	}: {
		draft: Draft;
		label: string;
		name: (did: string) => string;
		stale?: string[];
	} = $props();

	const assignments = $derived(
		Map.groupBy([...draft.retained, ...draft.added], ({ author }) => author)
	);

	const dropped = $derived(draft.base.cast.filter((did) => !draft.cast.includes(did)));
	const removed = $derived(draft.base.memberRoles.filter((role) => !draft.retained.includes(role)));
</script>

<div>
	<h3>{label} · {draft.base.closed ? 'Closed' : 'Open'}</h3>
	<p class="m-field__help">
		{draft.base.turnDays ? `In order · ${draft.base.turnDays} days per turn` : 'Free posting'}
	</p>
	<ol>
		{#each draft.cast as player (player)}
			<li>
				<strong><bdi>{name(player)}</bdi></strong>
				{#if name(player) !== player}<small><bdi>{player}</bdi></small>{/if}
				{#each assignments.get(player) ?? [] as role (role.id)}
					<span><bdi>{stale.includes(role.id) ? 'Changed or unavailable' : role.name}</bdi></span>
				{/each}
			</li>
		{/each}
	</ol>
	{#if dropped.length}
		<p>
			Leaving the cast: {#each dropped as did, index (did)}{index ? ', ' : ''}<bdi>{did}</bdi
				>{/each}
		</p>
	{/if}
	{#if removed.length}
		<p>
			Removing assignments: {#each removed as role, index (role.id)}{index ? ', ' : ''}<bdi
					>{role.name}</bdi
				>
				(<bdi>{name(role.author)}</bdi>){/each}
		</p>
	{/if}
</div>

<style>
	div {
		min-width: 0;
		overflow-wrap: anywhere;
	}
	h3 {
		font: 600 16px/24px var(--font-ui);
		margin: 0;
	}
	ol {
		list-style: decimal;
		padding-inline-start: 3ch;
		margin-block: 8px;
	}
	li {
		padding: 8px 0;
		border-bottom: 1px solid var(--line);
	}
	p {
		margin: 4px 0;
	}
	small {
		display: block;
		color: var(--ink-muted);
	}
	span {
		display: inline-block;
		max-width: calc(100% - 8px);
		margin-inline-start: 8px;
		color: var(--accent-ink);
	}
</style>
