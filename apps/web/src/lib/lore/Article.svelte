<script lang="ts">
	import Inline from '#lib/links/Inline.svelte';
	import type { article } from './article.js';
	import { copyLink } from './pages.js';

	let {
		blocks,
		links = true,
		sectionLink
	}: {
		blocks: ReturnType<typeof article>;
		links?: boolean;
		sectionLink?: (id: string) => string | undefined;
	} = $props();

	let result = $state.raw<Awaited<ReturnType<typeof copyLink>>>();
	let attempt = 0;

	async function copy(path: string) {
		const current = ++attempt;
		result = undefined;
		const link = await copyLink(path);

		if (current === attempt) result = link;
	}
</script>

<div class="m-vt-pane m-prose m-prose--lead">
	{#each blocks as block, i (i)}
		{#if block.kind === 'heading'}
			{@const path = sectionLink?.(block.id)}
			<div class="heading">
				{#if block.level === 2}
					<h2 id={block.id} dir="auto">{block.text}</h2>
				{:else}
					<h3 id={block.id} dir="auto">{block.text}</h3>
				{/if}
				{#if path}
					<button
						type="button"
						class="m-icon-button m-icon-button--variant_standard m-icon-button--size_sm"
						aria-label={`Copy section link: ${block.text}`}
						title="Copy link to this revision"
						onclick={() => copy(path)}
					>
						<span class="m-icon m-icon--sm" aria-hidden="true">link</span>
					</button>
					<span aria-live="polite" class="notice">
						{#if path === result?.path}
							{result.manual ? 'Copy manually:' : 'Copied'}
						{/if}
					</span>
				{/if}
			</div>
			{#if path && path === result?.path && result.manual}
				<div class="m-input__root">
					<input
						class="m-input__control"
						aria-label="Section link"
						readonly
						value={result.manual}
						onfocus={(event) => event.currentTarget.select()}
					/>
				</div>
			{/if}
		{:else if block.kind === 'table'}
			<!-- svelte-ignore a11y_no_noninteractive_tabindex (Keyboard readers must be able to scroll wide tables.) -->
			<div class="scroll" role="region" aria-label="Lore table" tabindex="0">
				<table>
					<thead>
						<tr>
							{#each block.headings as title, j (j)}
								<th dir="auto" scope="col"><Inline {links} rich text={title} /></th>
							{/each}
						</tr>
					</thead>
					<tbody>
						{#each block.rows as row, j (j)}
							<tr>
								{#each row as cell, k (k)}
									<td dir="auto"><Inline {links} rich text={cell} /></td>
								{/each}
							</tr>
						{/each}
					</tbody>
				</table>
			</div>
		{:else if block.kind === 'list'}
			<svelte:element this={block.ordered ? 'ol' : 'ul'} dir="auto">
				{#each block.items as item, j (j)}
					<li value={item.number}><Inline {links} rich text={item.text} /></li>
				{/each}
			</svelte:element>
		{:else if block.kind === 'quote'}
			{#if block.label}
				<div role="note" class="callout" class:tip={block.label === 'Tip'}>
					<strong>{block.label}</strong>
					<p dir="auto"><Inline {links} rich text={block.text} /></p>
				</div>
			{:else}
				<blockquote dir="auto"><Inline {links} rich text={block.text} /></blockquote>
			{/if}
		{:else if block.kind === 'rule'}
			<hr />
		{:else if block.kind === 'oversize'}
			<p>Shorten the page to preview it.</p>
		{:else if block.kind === 'spoiler'}
			{#key block}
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
						<Inline {links} rich text={block.text} />
					</div>
				</details>
			{/key}
		{:else}
			<p dir="auto"><Inline {links} rich text={block.text} /></p>
		{/if}
	{/each}
</div>

<style>
	.m-prose {
		min-width: 0;
		max-width: none;
		overflow-wrap: anywhere;
	}
	p,
	li,
	blockquote,
	.m-collapsible__content {
		white-space: pre-wrap;
	}
	.m-collapsible__content {
		font: 400 calc(16px * var(--text-scale, 1)) / 1.6 var(--font-reading);
	}
	details[open] .show,
	details:not([open]) .hide,
	summary::-webkit-details-marker {
		display: none;
	}
	.heading {
		margin: 1.4em 0 0.35em;
		display: flex;
		align-items: center;
		gap: 4px;
	}
	.heading:first-child {
		margin-top: 0;
	}
	h2,
	h3 {
		margin: 0;
		scroll-margin-top: calc(var(--chrome-offset, 72px) + 12px);
	}
	h2 {
		font-family: var(--font-display);
		font-weight: var(--display-weight);
		font-size: calc(24px * var(--display-adjust, 1));
		line-height: 1.2;
		text-transform: var(--display-case);
		letter-spacing: var(--display-tracking);
	}
	h3 {
		font: 600 1.1em / 1.3 var(--font-reading);
	}
	.notice {
		flex: none;
		font: var(--text-ui-meta);
		color: var(--ink-muted);
	}
	.m-input__root {
		margin-bottom: 0.75em;
	}
	.m-prose :global(ol) {
		padding-inline-start: 2.5em;
	}
	.callout {
		margin-block: 0.9em;
		padding-inline-start: 14px;
		border-inline-start: 3px solid var(--ornament-soft);
	}
	.callout strong {
		font: var(--text-ui-label);
		color: var(--accent-ink);
	}
	.tip {
		border-color: var(--positive);
	}
	.tip strong {
		color: var(--positive-ink);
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
