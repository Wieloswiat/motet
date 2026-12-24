<script lang="ts">
	import type { Snippet } from 'svelte';
	import { readerFilters, visibility, type Item } from './reading.js';

	let {
		author,
		text,
		record,
		content,
		spoiler,
		preview = false,
		children
	}: Item & { preview?: boolean; children: Snippet } = $props();

	const filters = readerFilters();
	const item = $derived({ author, text, record, content, spoiler, settings: filters() });
	const result = $derived(visibility(item.settings, item));
	let revealed = $state.raw<Item>();
</script>

{#if result === 'show' && (!preview || author)}
	{@render children()}
{:else if !preview && result !== 'pending'}
	{#if result === 'hidden'}
		<p class="m-field__help">Hidden by safety settings</p>
	{:else if filters()}
		<div class="notice">
			<span class="m-icon" aria-hidden="true"
				>{result.startsWith('From someone') ? 'volume_off' : 'visibility_off'}</span
			>
			<span>{result}</span>
			<button
				type="button"
				class="m-button m-button--variant_text m-button--size_sm"
				aria-expanded={revealed === item}
				onclick={() => (revealed = revealed === item ? undefined : item)}
				>{revealed === item ? 'Hide' : 'Show'}</button
			>
		</div>
		{#if revealed === item}{@render children()}{/if}
	{:else}
		{#key item}
			<details>
				<summary>{result} · <span class="open">Show</span><span class="close">Hide</span></summary>
				{@render children()}
			</details>
		{/key}
	{/if}
{/if}

<style>
	.notice {
		display: flex;
		align-items: center;
		gap: 8px;
		flex-wrap: wrap;
	}
	summary {
		cursor: pointer;
	}
	.notice,
	summary {
		color: var(--ink-muted);
		font: 500 14px/20px var(--font-ui);
		padding: 12px 0;
	}
	summary span {
		color: var(--accent-ink);
	}
	details[open] > summary .open,
	details:not([open]) > summary .close {
		display: none;
	}
</style>
