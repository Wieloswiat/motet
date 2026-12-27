<script lang="ts">
	import { resolve } from '$app/paths';
	import { untrack } from 'svelte';
	import { SvelteSet } from 'svelte/reactivity';
	import { ancestors, branches, pageTitle, type Branch, type TreePage } from './pages.js';

	type Navigation =
		{ world: string; onselect?: never } | { world?: never; onselect: (page: string) => void };

	let {
		world,
		onselect,
		pages,
		active,
		q
	}: Navigation & { pages: TreePage[]; active?: string; q?: string } = $props();

	const params = $derived(world && { world: encodeURIComponent(world) });
	const suffix = $derived(world && q ? `&q=${encodeURIComponent(q)}` : '');
	const roots = $derived(branches(pages, !!q));
	const index = $derived(new Map(pages.map((page) => [page.page, page])));
	let browsing = $state(untrack(() => !!q || (!!onselect && !active)));
	const closed = new SvelteSet<string>();
	let focused = $state<string>();

	const stop = $derived(
		[focused, active].find((id) => id && visible(roots, id)) ?? roots[0]?.page.page
	);

	function visible(nodes: Branch[], id: string): boolean {
		return nodes.some(
			({ page, children }) => page.page === id || (!closed.has(page.page) && visible(children, id))
		);
	}

	// A link in the article can select a page inside a collapsed branch.
	$effect(() => {
		const selected = active && index.get(active);
		focused = active;

		if (!q) browsing = !!onselect && !active;

		if (selected) {
			for (const parent of ancestors(selected, index)) closed.delete(parent.page);
		}
	});

	function toggle(id: string) {
		focused = id;

		if (closed.has(id)) closed.delete(id);
		else closed.add(id);
	}

	function move(event: KeyboardEvent) {
		if (event.ctrlKey || event.metaKey || event.altKey || !(event.target instanceof HTMLElement))
			return;
		const tree = event.currentTarget;
		const item = event.target.closest('li');

		if (!(tree instanceof HTMLElement) || !item?.dataset.page) return;
		const id = item.dataset.page;
		const items = Array.from(tree.querySelectorAll('li'));
		const index = items.indexOf(item);
		let next: HTMLElement | null | undefined;

		switch (event.key) {
			case 'ArrowUp':
				next = items[index - 1];
				break;
			case 'ArrowDown':
				next = items[index + 1];
				break;
			case 'Home':
				next = items[0];
				break;
			case 'End':
				next = items.at(-1);
				break;
			case 'ArrowRight':
				if (closed.has(id)) closed.delete(id);
				else next = item.querySelector('li');
				break;
			case 'ArrowLeft':
				if (item.querySelector('li')) closed.add(id);
				else next = item.parentElement?.closest('li');
				break;
			case '*':
				closed.clear();
				break;
			case ' ':
			case 'Enter':
				if (event.target instanceof HTMLButtonElement) return;

				if (onselect) onselect(id);
				else item.querySelector('a')?.click();
				break;
			default:
				if (event.key.length !== 1) return;
				next = items
					.slice(index + 1)
					.concat(items.slice(0, index + 1))
					.find((li) => li.ariaLabel?.toLowerCase().startsWith(event.key.toLowerCase()));
		}

		event.preventDefault();
		next?.focus();
	}
</script>

{#snippet rows(nodes: Branch[], depth: number)}
	{#each nodes as { page, children } (page.page)}
		{@const branch = children.length > 0}
		{@const open = branch && !closed.has(page.page)}
		{@const label = pageTitle(page, index)}
		<li
			class="m-tree__item"
			role="treeitem"
			aria-level={depth}
			aria-selected={page.page === active}
			aria-expanded={branch ? open : undefined}
			aria-label={label + (page.stub ? ' (stub)' : '')}
			data-page={page.page}
			style:--level={Math.min(depth, 4)}
			tabindex={stop === page.page ? 0 : -1}
			onfocus={() => (focused = page.page)}
		>
			<div class="m-tree__row">
				{#if branch}
					<button
						type="button"
						class="m-tree__toggle"
						aria-label={`${open ? 'Collapse' : 'Expand'} ${label}`}
						tabindex="-1"
						onclick={() => toggle(page.page)}
					>
						<span class="m-icon" aria-hidden="true">chevron_right</span>
					</button>
				{/if}
				{#snippet contents()}
					{#if branch || depth === 1}<span class="m-icon m-tree__icon" aria-hidden="true"
							>menu_book</span
						>{/if}
					<bdi class="m-tree__label">{label}</bdi>
					{#if branch}<span class="m-tree__count">{children.length}</span>
					{:else if page.stub}<span class="m-tree__count">stub</span>{/if}
				{/snippet}
				{#if onselect}
					<button
						class="select"
						type="button"
						tabindex="-1"
						class:context={q && !page.matches}
						title={label}
						aria-current={page.page === active ? 'page' : undefined}
						onclick={() => onselect(page.page)}>{@render contents()}</button
					>
				{:else if params}
					<a
						tabindex="-1"
						class:context={q && !page.matches}
						title={label}
						aria-current={page.page === active ? 'page' : undefined}
						href={resolve(
							`/w/[world]/lore?page=${encodeURIComponent(page.page)}${suffix}#article`,
							params
						)}
					>
						{@render contents()}</a
					>
				{/if}
			</div>
			{#if open}
				<ul class="m-tree__group" role="group">{@render rows(children, depth + 1)}</ul>
			{/if}
		</li>
	{/each}
{/snippet}

{#if roots.length}
	<button
		type="button"
		class="browse m-button m-button--variant_outline m-button--size_sm"
		aria-expanded={browsing}
		onclick={() => (browsing = !browsing)}
	>
		<span class="m-icon" aria-hidden="true">menu_book</span>{browsing
			? 'Hide pages'
			: 'Browse pages'}
		<span class="m-icon" aria-hidden="true">{browsing ? 'expand_less' : 'expand_more'}</span>
	</button>
	<ul
		class="m-tree__root"
		class:collapsed={!browsing}
		role="tree"
		aria-label="Lore"
		onkeydown={move}
	>
		{@render rows(roots, 1)}
	</ul>
{/if}

<style>
	.m-tree__root {
		overflow: auto;
		max-height: calc(100dvh - var(--chrome-offset, 72px) - 128px);
	}
	button {
		padding-block: 8px;
		cursor: pointer;
	}
	.select {
		text-align: start;
	}
	a,
	.select {
		display: flex;
		align-items: center;
		gap: 6px;
		min-width: 0;
		flex: 1;
		align-self: stretch;
		color: inherit;
		text-decoration: none;
	}
	.context:not([aria-current]) {
		color: var(--ink-muted);
	}
	.browse {
		display: none;
	}
	@media (max-width: 740px) {
		.browse {
			display: inline-flex;
		}
		.collapsed {
			display: none;
		}
		.m-tree__root {
			max-height: 34dvh;
		}
	}
</style>
