<script lang="ts">
	import { targetPath } from '#lib/links/targets.js';
	import { copyLink } from '#lib/lore/pages.js';

	let {
		author,
		card,
		compact = false
	}: { author: string; card: { rkey: string; name: string }; compact?: boolean } = $props();

	const path = $derived(targetPath({ kind: 'character', author, rkey: card.rkey }));
	const label = $derived(`Copy link to ${card.name}`);
	let result = $state.raw<Awaited<ReturnType<typeof copyLink>>>();
	const current = $derived(result?.path === path ? result : undefined);
</script>

{#if path}
	<button
		type="button"
		class={compact
			? 'compact m-icon-button m-icon-button--variant_standard'
			: 'm-button m-button--variant_text'}
		aria-label={label}
		title={label}
		onclick={async () => {
			if (!path) return;
			result = undefined;
			result = await copyLink(path);
		}}
	>
		<span aria-hidden="true" class="m-icon">{current && !current.manual ? 'check' : 'link'}</span>
		{#if !compact}Copy link{/if}
	</button>
	<span class="m-visually-hidden" role="status">
		{#if current}{current.manual ? 'Copy the link manually.' : 'Link copied.'}{/if}
	</span>
	{#if current?.manual}
		<div class="m-input__root">
			<input
				class="m-input__control"
				aria-label="Public link to {card.name}"
				readonly
				value={current.manual}
				onfocus={(event) => event.currentTarget.select()}
			/>
		</div>
	{/if}
{/if}

<style>
	.compact {
		position: absolute;
		inset-block-start: 12px;
		inset-inline-end: 8px;
	}
	.m-input__root {
		min-width: 0;
		max-width: 100%;
		width: 100%;
	}
</style>
