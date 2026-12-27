<script lang="ts">
	import Inline from '#lib/links/Inline.svelte';
	import { displayedProse } from './prose/format.js';

	let {
		body,
		ooc = false,
		preview = false,
		source = $bindable(false)
	}: { body: string; ooc?: boolean; preview?: boolean; source?: boolean } = $props();

	const formatted = $derived(displayedProse(body) !== body);
</script>

<pre
	class="m-prose post-body"
	class:m-prose--ui={ooc}
	dir="auto">{#if source || !formatted}{body}{:else}<Inline
			text={body}
			rich
			links={false}
		/>{/if}</pre>
{#if !preview && formatted}
	<button
		class="m-button m-button--variant_text m-button--size_sm"
		type="button"
		onclick={() => (source = !source)}>{source ? 'Show formatting' : 'Show source'}</button
	>
{/if}

<style>
	.post-body {
		margin: 0;
		white-space: pre-wrap;
		overflow-wrap: anywhere;
	}
	button {
		justify-self: start;
	}
</style>
