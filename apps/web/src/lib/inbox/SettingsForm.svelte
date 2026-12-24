<script lang="ts">
	import type { Snippet } from 'svelte';
	import { preferences, type Settings, type Save } from './client.js';
	import { resource } from './resource.svelte.js';

	let { did, children }: { did: string; children: Snippet<[Settings, Save]> } = $props();
	const state = resource(() => did, preferences);
</script>

{#if state.data}
	<fieldset disabled={state.busy} aria-busy={state.busy}>
		{@render children(state.data, state.refresh)}
	</fieldset>
{/if}
{#if state.issue}
	<p role="alert">{state.issue}</p>
	<button type="button" class="m-button m-button--variant_outline" onclick={() => state.refresh()}
		>Refresh</button
	>
{/if}
<p class="m-field__help" role="status">{state.status}</p>

<style>
	fieldset {
		min-width: 0;
		padding: 0;
		margin: 0;
		border: 0;
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 16px;
	}
	p {
		margin: 0;
	}
	p:empty {
		display: none;
	}
</style>
