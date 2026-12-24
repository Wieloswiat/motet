<script lang="ts">
	let { lane = $bindable() }: { lane: 'both' | 'ic' | 'ooc' } = $props();
	const keys = ['both', 'ic', 'ooc'] as const;
	const labels = { both: 'All', ic: 'In character', ooc: 'Out of character' };
</script>

<div role="group" aria-label="Filter posts by lane">
	{#each keys as key (key)}
		<button
			type="button"
			class="m-chip m-chip--kind_filter"
			aria-pressed={lane === key}
			onclick={() => (lane = key)}>{labels[key]}</button
		>
	{/each}
</div>

<style>
	div {
		display: flex;
		flex-wrap: wrap;
		gap: 6px;
		margin-inline-start: auto;
	}
</style>
