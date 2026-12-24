<script lang="ts">
	import { Popover } from '@ark-ui/svelte/popover';

	let { did }: { did: string } = $props();
	let notice = $state('');

	async function copy() {
		try {
			await navigator.clipboard.writeText(did);
			notice = 'Copied';
		} catch {
			notice = 'Select the ID to copy it manually.';
		}
	}
</script>

{#key did}
	<Popover.Root
		lazyMount
		unmountOnExit
		positioning={{ placement: 'bottom-start', gutter: 6 }}
		onOpenChange={() => (notice = '')}
	>
		<Popover.Trigger class="world-id" type="button">
			World ID <span class="m-icon" aria-hidden="true">expand_more</span>
		</Popover.Trigger>
		<Popover.Positioner class="world-id-anchor">
			<Popover.Content class="m-popover__root">
				<div class="m-popover__header">
					<Popover.Title class="m-popover__title">World ID</Popover.Title>
					<Popover.CloseTrigger
						class="m-icon-button m-icon-button--variant_standard"
						aria-label="Close World ID"
					>
						<span class="m-icon" aria-hidden="true">close</span>
					</Popover.CloseTrigger>
				</div>
				<div class="m-popover__body">
					<code dir="ltr">{did}</code>
					<div class="copy">
						<span role="status">{notice}</span>
						<button
							type="button"
							class="m-button m-button--variant_tonal m-button--size_sm"
							onclick={copy}
						>
							<span class="m-icon" aria-hidden="true">content_copy</span>Copy ID
						</button>
					</div>
				</div>
			</Popover.Content>
		</Popover.Positioner>
	</Popover.Root>
{/key}

<style>
	:global(.world-id) {
		display: inline-flex;
		align-items: center;
		min-height: 28px;
		gap: 2px;
		font: 500 13px/18px var(--font-ui);
		color: var(--accent-ink);
		cursor: pointer;
	}
	:global(.world-id:hover) {
		text-decoration: underline;
	}
	:global(.world-id-anchor) {
		z-index: 20;
	}
	code {
		display: block;
		font: 13px/20px var(--font-mono);
		color: var(--ink);
		user-select: all;
		overflow-wrap: anywhere;
	}
	.copy {
		margin-top: 12px;
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 12px;
		color: var(--ink-muted);
		font: var(--text-ui-body);
	}
</style>
