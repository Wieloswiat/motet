<script lang="ts">
	import { imageBlob } from '#lib/post-images/images.js';
	import type { Portrait } from './characters.js';

	let { portrait }: { portrait: Portrait } = $props();
	const jpeg = $derived(portrait.jpeg);
	let src = $state<string>();

	$effect(() => {
		try {
			const url = URL.createObjectURL(imageBlob(jpeg, 'portrait'));
			src = url;

			return () => URL.revokeObjectURL(url);
		} catch {
			src = undefined;
		}
	});
</script>

{#if src}
	<img
		{src}
		alt={portrait.alt || 'Portrait preview'}
		draggable="false"
		onerror={() => (src = undefined)}
	/>
{:else}
	<span class="m-field__help">Portrait unavailable.</span>
{/if}

<style>
	img {
		display: block;
		width: 100%;
		height: 100%;
		object-fit: contain;
		background: var(--surface-quiet);
	}
</style>
