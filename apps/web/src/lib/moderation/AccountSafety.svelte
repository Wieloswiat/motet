<script lang="ts">
	import SafetyPanel from './SafetyPanel.svelte';

	let { actor, subject }: { actor: string; subject: string } = $props();
	let open = $state(false);
</script>

{#if actor && subject && actor !== subject}
	<button
		class="m-button m-button--variant_text m-button--size_sm"
		type="button"
		aria-expanded={open}
		onclick={() => (open = !open)}
	>
		<span class="m-icon" aria-hidden="true">shield</span>Mute or block
	</button>
	{#if open}
		<div class="panel">
			{#key actor + ':' + subject}<SafetyPanel {actor} {subject} />{/key}
		</div>
	{/if}
{/if}

<style>
	.panel {
		flex-basis: 100%;
		max-width: 48ch;
		padding: 14px;
		border-radius: var(--radius-md);
		background: var(--surface-quiet);
	}
</style>
