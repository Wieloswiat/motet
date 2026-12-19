<script lang="ts">
	import { previewPost, type ProseNode } from './prose-preview.js';

	let { source, createdAt }: { source: string; createdAt?: string } = $props();
	let active = $state.raw<{ source: string; createdAt?: string; controller: AbortController }>();
	let result = $state.raw<ProseNode[] | 'pending' | 'failed'>();

	// Editing must invalidate even an in-flight request, not start a new one.
	$effect(() => {
		const request = active;

		if (!request) return;

		if (request.source !== source || request.createdAt !== createdAt) {
			active = undefined;
			result = undefined;
		}

		return () => request.controller.abort();
	});

	async function toggle(): Promise<void> {
		if (result && result !== 'failed') {
			active = undefined;
			result = undefined;

			return;
		}

		const controller = new AbortController();
		active = { source, createdAt, controller };
		result = 'pending';

		try {
			const nodes = await previewPost({ source, createdAt }, controller.signal);

			if (!controller.signal.aborted) result = nodes;
		} catch {
			if (!controller.signal.aborted) result = 'failed';
		}
	}
</script>

{#snippet prose(nodes: ProseNode[])}
	{#each nodes as node (node)}
		{#if 'text' in node}{node.text}
		{:else if node.tag === 'br'}<br />
		{:else}<svelte:element this={node.tag}>{@render prose(node.children)}</svelte:element>{/if}
	{/each}
{/snippet}

<div class="preview">
	<button
		class="m-button m-button--variant_text m-button--size_sm"
		type="button"
		aria-expanded={Array.isArray(result)}
		disabled={!source.trim()}
		onclick={toggle}
	>
		{result === 'pending'
			? 'Cancel preview'
			: Array.isArray(result)
				? 'Hide preview'
				: 'Preview Typst'}
	</button>
	{#if result === 'pending'}
		<p class="m-field__help" role="status">Preparing preview…</p>
	{:else if result === 'failed'}
		<p class="m-field__help" role="alert">
			Couldn’t preview this post. The Typst source is still available.
		</p>
	{:else if result}
		<section class="m-prose" aria-label="Typst preview">
			{@render prose(result)}
		</section>
	{/if}
</div>

<style>
	.preview {
		min-width: 0;
	}
	section {
		margin-block: 8px;
		padding-inline-start: 16px;
		border-inline-start: 2px solid var(--line);
		overflow-wrap: anywhere;
	}
	section :global(pre) {
		white-space: pre-wrap;
	}
</style>
