<script lang="ts">
	import type { Snippet } from 'svelte';
	import Article from '#lib/lore/Article.svelte';
	import { article } from '#lib/lore/article.js';
	import { ancestors, pageTitle } from '#lib/lore/pages.js';
	import { localPreferences } from '#lib/motet/local-preferences.svelte.js';
	import type { Content, Entry, Library } from './api.js';

	let {
		page,
		pages,
		current,
		onselect,
		actions
	}: {
		page: Content;
		pages: Library['pages'];
		current?: Entry;
		onselect?: (id: string) => void;
		actions?: Snippet;
	} = $props();

	const prefs = localPreferences();
	const index = $derived(new Map(pages.map((item) => [item.page, item])));
	const blocks = $derived(article(page.body));
</script>

{#snippet links(title: string, group: Library['pages'])}
	{#if group.length}
		<section aria-label={title}>
			<h3>{title}</h3>
			<div class="line">
				{#each group as item (item.page)}
					{#if onselect}
						<button
							class="m-chip m-chip--kind_fact"
							type="button"
							onclick={() => onselect(item.page)}
						>
							<span class="m-icon" aria-hidden="true">menu_book</span><bdi
								>{pageTitle(item, index)}</bdi
							>
						</button>
					{:else}<span class="m-chip m-chip--kind_fact"><bdi>{pageTitle(item, index)}</bdi></span
						>{/if}
				{/each}
			</div>
		</section>
	{/if}
{/snippet}

<article>
	{#if current && onselect && current.parent}
		<nav class="m-breadcrumb__root" aria-label="Parent pages">
			<ol class="m-breadcrumb__list">
				{#each ancestors(current, index) as parent (parent.page)}
					<li class="m-breadcrumb__item">
						<button class="m-breadcrumb__link" type="button" onclick={() => onselect(parent.page)}
							><bdi>{parent.title}</bdi></button
						>
						<span class="m-icon m-breadcrumb__separator" aria-hidden="true">chevron_right</span>
					</li>
				{/each}
			</ol>
		</nav>
	{/if}
	<h2 class="m-flanked" dir="auto">{page.title.trim() || 'Untitled page'}</h2>
	<div class="line">
		<span class="m-meta"
			><span class="m-icon m-icon--sm" aria-hidden="true">lock</span>Members only</span
		>
		{#if current}
			<span class="m-meta"
				>Edited <time datetime={current.updatedAt}>{prefs.dateLabel(current.updatedAt)}</time></span
			>
		{/if}
		{@render actions?.()}
	</div>
	{#if page.info.length}
		<dl class="m-datalist__root m-datalist__root--variant_stacked m-ornamented m-pad">
			{#each page.info as fact, i (i)}
				<div class="m-datalist__item m-datalist__item--variant_stacked">
					<dt class="m-datalist__label m-datalist__label--variant_stacked" dir="auto">
						{fact.label}
					</dt>
					<dd class="m-datalist__value m-datalist__value--variant_stacked" dir="auto">
						{fact.value}
					</dd>
				</div>
			{/each}
		</dl>
	{/if}
	{#if page.body.trim()}
		{#key current?.revision}<Article {blocks} links={false} />{/key}
	{:else}<p>Nobody has written this page yet.</p>{/if}
	{#if current}
		{@render links(
			'Subpages',
			pages.filter((p) => p.parent === current.page)
		)}
		{@render links(
			'Mentioned in',
			pages.filter((p) => p.links.includes(current.page))
		)}
	{/if}
	{@render links(
		'Related pages',
		pages.filter((p) => page.links.includes(p.page))
	)}
</article>

<style>
	article {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 14px;
	}
	h2 {
		margin: 0;
		font-family: var(--font-display);
		font-weight: var(--display-weight);
		font-size: calc(38px * var(--display-adjust, 1));
		line-height: 1.1;
		text-transform: var(--display-case);
		letter-spacing: var(--display-tracking);
		text-wrap: balance;
	}
	h3 {
		margin: 0 0 6px;
		font: var(--text-ui-label);
		color: var(--ink-muted);
	}
	.line,
	ol {
		display: flex;
		flex-wrap: wrap;
		gap: 8px;
		align-items: center;
	}
	.m-meta,
	.m-chip,
	.m-breadcrumb__link {
		white-space: normal;
		height: auto;
		max-width: 100%;
	}
	.m-breadcrumb__item {
		min-width: 0;
	}
	button {
		cursor: pointer;
	}
</style>
