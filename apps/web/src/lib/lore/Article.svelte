<script lang="ts">
	import type { article } from './article.js';

	let { blocks }: { blocks: ReturnType<typeof article> } = $props();
</script>

<div class="m-vt-pane m-prose m-prose--lead">
	{#each blocks as block, i (i)}
		{#if block.kind === 'heading'}
			<h2 id={block.id} dir="auto">{block.text}</h2>
		{:else if block.kind === 'table'}
			<div class="scroll">
				<table>
					<thead
						><tr
							>{#each block.headings as title, j (j)}<th dir="auto" scope="col">{title}</th
								>{/each}</tr
						></thead
					>
					<tbody>
						{#each block.rows as row, j (j)}
							<tr
								>{#each row as cell, k (k)}<td dir="auto">{cell}</td>{/each}</tr
							>
						{/each}
					</tbody>
				</table>
			</div>
		{:else if block.kind === 'spoiler'}
			{#key block.text}
				<details class="m-collapsible__root m-collapsible__root--variant_spoiler">
					<summary class="m-collapsible__trigger m-collapsible__trigger--variant_spoiler">
						<span class="m-icon" aria-hidden="true">visibility_off</span>
						<span class="m-collapsible__label m-collapsible__label--variant_spoiler">Spoiler</span>
						<bdi class="m-collapsible__topic m-collapsible__topic--variant_spoiler"
							>{block.topic}</bdi
						>
						<span
							aria-hidden="true"
							class="m-collapsible__action m-collapsible__action--variant_spoiler"
							><span class="show">Show</span><span class="hide">Hide</span></span
						>
					</summary>
					<div dir="auto" class="m-collapsible__content m-collapsible__content--variant_spoiler">
						{block.text}
					</div>
				</details>
			{/key}
		{:else}
			<p dir="auto">{block.text}</p>
		{/if}
	{/each}
</div>

<style>
	.m-prose {
		max-width: none;
		overflow-wrap: anywhere;
	}
	p,
	.m-collapsible__content {
		white-space: pre-wrap;
	}
	.m-collapsible__content {
		font: 400 16px/1.6 var(--font-reading);
	}
	details[open] .show,
	details:not([open]) .hide,
	summary::-webkit-details-marker {
		display: none;
	}
	h2 {
		margin: 1.4em 0 0.35em;
		font-family: var(--font-display);
		font-weight: var(--display-weight);
		font-size: calc(24px * var(--display-adjust, 1));
		line-height: 1.2;
		text-transform: var(--display-case);
		letter-spacing: var(--display-tracking);
		scroll-margin-top: calc(var(--chrome-offset, 72px) + 12px);
	}
	.scroll {
		overflow-x: auto;
		margin-block: 0.75em;
	}
	table {
		width: 100%;
		border-collapse: collapse;
		font: 400 14px/20px var(--font-ui);
	}
	th,
	td {
		text-align: start;
		padding: 8px 10px;
		border-bottom: 1px solid var(--line);
		vertical-align: top;
		min-width: 6em;
	}
	th {
		font-weight: 600;
		color: var(--ink-muted);
		font-size: 13px;
	}
</style>
