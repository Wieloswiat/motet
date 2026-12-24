<script lang="ts">
	import { resolve } from '$app/paths';
	import type { at_motet_pilot_loredefs as lore } from '@motet/lexicons';
	import { SvelteSet } from 'svelte/reactivity';
	import { branches, type Branch } from './pages.js';

	let {
		world,
		pages,
		active,
		q
	}: { world: string; pages: lore.Summary[]; active?: string; q?: string } = $props();

	const params = $derived({ world: encodeURIComponent(world) });
	const suffix = $derived(q ? `&q=${encodeURIComponent(q)}` : '');
	const roots = $derived(branches(q ? pages.filter((p) => p.matches) : pages));
	const closed = new SvelteSet<string>();
	let focused = $state<string>();

	const stop = $derived(
		[focused, active].find(
			(id) => id && pages.some((page) => page.page === id && (!q || page.matches))
		) ?? roots[0]?.page.page
	);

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
				item.querySelector('a')?.click();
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
		<li
			class="m-tree__item"
			role="treeitem"
			aria-level={depth}
			aria-selected={page.page === active}
			aria-expanded={branch ? open : undefined}
			aria-label={page.title + (page.stub ? ' (stub)' : '')}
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
						aria-label={`${open ? 'Collapse' : 'Expand'} ${page.title}`}
						tabindex="-1"
						onclick={() => toggle(page.page)}
					>
						<span class="m-icon" aria-hidden="true">chevron_right</span>
					</button>
				{/if}
				<a
					tabindex="-1"
					title={page.title}
					href={resolve(
						`/w/[world]/lore?page=${encodeURIComponent(page.page)}${suffix}#article`,
						params
					)}
				>
					{#if branch || depth === 1}<span class="m-icon m-tree__icon" aria-hidden="true"
							>menu_book</span
						>{/if}
					<bdi class="m-tree__label">{page.title}</bdi>
					{#if branch}<span class="m-tree__count">{children.length}</span>
					{:else if page.stub}<span class="m-tree__count">stub</span>{/if}
				</a>
			</div>
			{#if open}
				<ul class="m-tree__group" role="group">{@render rows(children, depth + 1)}</ul>
			{/if}
		</li>
	{/each}
{/snippet}

{#if roots.length}
	<ul class="m-tree__root" role="tree" aria-label="Lore" onkeydown={move}>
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
	a {
		display: flex;
		align-items: center;
		gap: 6px;
		min-width: 0;
		flex: 1;
		align-self: stretch;
		color: inherit;
		text-decoration: none;
	}
	@media (max-width: 740px) {
		.m-tree__root {
			max-height: 34dvh;
		}
	}
</style>
