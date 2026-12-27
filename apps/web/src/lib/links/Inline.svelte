<script lang="ts">
	import { resolve } from '$app/paths';
	import { inline } from './inline.js';

	let {
		text,
		rich = false,
		links = true
	}: { text: string; rich?: boolean; links?: boolean } = $props();

	function reader(href: string) {
		// SAFETY: targetPath builds only reader routes. SvelteKit takes a path without its leading slash.
		return [href.slice(1)] as Parameters<typeof resolve>;
	}
</script>

{#each inline(text, rich, links) as part, i (i)}
	{#if part.kind === 'link'}
		<a
			href={resolve(...reader(part.href))}
			data-sveltekit-preload-data="false"
			data-sveltekit-preload-code="off"><bdi>{part.text}</bdi></a
		>
	{:else if part.kind === 'em'}<em>{part.text}</em>
	{:else if part.kind === 'strong'}<strong>{part.text}</strong>
	{:else if part.kind === 'code'}<code>{part.text}</code>
	{:else}{part.text}{/if}
{/each}

<style>
	a {
		color: var(--accent-ink);
		text-decoration-line: underline;
		text-underline-offset: 0.18em;
	}
	code {
		font-family: var(--font-mono);
		background: var(--surface-quiet);
		border-radius: var(--radius-sm);
		white-space: pre-wrap;
	}
</style>
