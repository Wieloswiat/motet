<script lang="ts">
	import type { Snippet } from 'svelte';

	let { label, path, children }: { label: string; path: string; children: Snippet<[() => void]> } =
		$props();

	const id = $props.id();
	let panel: HTMLDivElement;
	let message = $state('');

	async function copy() {
		try {
			await navigator.clipboard.writeText(new URL(path, location.origin).href);
			message = 'Link copied.';
		} catch {
			message = 'Could not copy the link. Check clipboard permissions.';
		}
	}
</script>

<button
	class="m-icon-button m-icon-button--variant_standard"
	type="button"
	aria-label={label}
	title={label}
	popovertarget={id}
	onclick={() => (message = '')}
>
	<span class="m-icon" aria-hidden="true">more_horiz</span>
</button>
<div bind:this={panel} {id} popover="auto" class="m-menu__root" role="group" aria-label={label}>
	<button class="m-menu__item" type="button" onclick={copy}
		><span class="m-icon" aria-hidden="true">link</span>Copy link</button
	>
	{@render children(() => panel.hidePopover())}
	<div aria-live="polite" class="m-field__help">{message}</div>
</div>

<style>
	[popover] {
		position: fixed;
		inset: 0;
		margin: auto;
		width: min(17rem, 94vw);
		max-block-size: min(80dvh, 30rem);
		overflow: auto;
		white-space: normal;
		font: var(--text-ui-body);
	}
	[popover]:not(:popover-open) {
		display: none;
	}
	@supports (position-area: bottom span-left) {
		[popover] {
			position-area: bottom span-left;
			position-try-fallbacks:
				flip-block,
				flip-inline,
				flip-block flip-inline;
			inset: auto;
			margin: 0;
			max-block-size: min(46dvh, 30rem);
		}
	}
	.m-field__help:not(:empty) {
		padding: 6px 12px;
	}
</style>
