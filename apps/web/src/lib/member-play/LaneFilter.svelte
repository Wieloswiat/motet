<script lang="ts">
	import type { Lane } from '@motet/design/engine';

	let { lane = $bindable() }: { lane: Lane } = $props();

	const lanes = [
		{ id: 'both', label: 'All' },
		{ id: 'ic', label: 'In character', icon: 'theater_comedy' },
		{ id: 'ooc', label: 'Out of character', icon: 'chat' }
	] as const;
</script>

<div class="m-lanes__root" role="group" aria-label="Filter posts by lane">
	{#each lanes as item (item.id)}
		<button
			type="button"
			class="m-lanes__item"
			aria-pressed={lane === item.id}
			onclick={() => (lane = item.id)}
		>
			{#if item.id !== 'both'}<span class="m-icon" aria-hidden="true">{item.icon}</span>{/if}
			{item.label}
		</button>
	{/each}
</div>

<style>
	.m-lanes__root {
		display: flex;
		max-width: 100%;
	}
	.m-lanes__item {
		display: flex;
		justify-content: center;
		gap: 6px;
		width: auto;
		height: auto;
		min-height: 36px;
		padding-inline: 10px;
		font: var(--text-ui-label);
	}
	@media (pointer: coarse) {
		.m-lanes__item {
			min-height: 44px;
		}
	}
	@container (max-width: 420px) {
		.m-lanes__root {
			width: 100%;
		}
		.m-lanes__item {
			flex: auto;
			padding-inline: 6px;
		}
		.m-icon {
			display: none;
		}
	}
</style>
