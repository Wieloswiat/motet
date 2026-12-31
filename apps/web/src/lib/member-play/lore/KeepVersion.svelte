<script lang="ts">
	let {
		checked = $bindable(),
		disabled,
		retaining
	}: {
		checked: boolean;
		disabled: boolean;
		retaining?: boolean;
	} = $props();
</script>

<div>
	<p>
		Current World members can read up to eight previous versions shared with them.
		{#if retaining}Saving will add the current version to that history.{/if}
	</p>
	<label
		><input type="checkbox" autocomplete="off" {disabled} bind:checked /> Keep this new version in history
		after the next edit</label
	>
</div>

<style>
	p {
		color: var(--ink-muted);
		margin: 0 0 6px;
	}
</style>
