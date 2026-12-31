<script lang="ts">
	import { flushSync, type Snippet } from 'svelte';
	import { displayedProse } from './prose/format.js';

	type Post = { body: string; character?: string; handle?: string };

	let {
		posts,
		enabled,
		children
	}: {
		posts: (Post | undefined)[];
		enabled: boolean;
		children: Snippet<[Snippet<[number]>]>;
	} = $props();

	let toggle = $state<HTMLButtonElement>();
	let input = $state<HTMLInputElement>();
	let open = $state(false);
	let query = $state('');
	let visit = $state.raw<{ at: number; direction: number }>();

	function fold(text: string) {
		return text
			.normalize('NFD')
			.toLowerCase()
			.replace(/\p{Diacritic}/gu, '')
			.replace(/\s+/gu, ' ')
			.trim();
	}

	function searchable(post: Post | undefined) {
		if (!post) return;

		return [fold(post.character ?? ''), fold(post.handle ?? ''), fold(displayedProse(post.body))];
	}

	// Parse and fold at most one checked page, once while the field is open.
	const fields = $derived(enabled && open ? posts.map(searchable) : []);
	const term = $derived(fold(query));

	const hits = $derived(
		term ? fields.flatMap((row, i) => (row?.some((field) => field.includes(term)) ? [i] : [])) : []
	);

	function step(direction: number) {
		if (!hits.length || document.hidden) return;
		const from = visit?.at ?? (direction > 0 ? -1 : 0);
		visit = { at: (from + direction + hits.length) % hits.length, direction };
	}

	function close() {
		open = false;
		query = '';
		visit = undefined;
	}

	$effect(() => {
		if (!enabled) close();
	});

	function focus(button: HTMLButtonElement) {
		button.focus({ preventScroll: true });
		button.scrollIntoView({ block: 'start' });
	}
</script>

<svelte:document
	onvisibilitychange={() => {
		if (document.hidden) flushSync(close);
	}}
/>

{#snippet steps(here: boolean)}
	{#each [-1, 1] as direction (direction)}
		{@const label = direction < 0 ? 'Previous match' : 'Next match'}
		<button
			type="button"
			class="m-icon-button m-icon-button--variant_standard"
			aria-label={label}
			title={label}
			disabled={!hits.length}
			{@attach here && visit?.direction === direction ? focus : undefined}
			onclick={() => step(direction)}
		>
			<span class="m-icon" aria-hidden="true"
				>{direction < 0 ? 'arrow_upward' : 'arrow_downward'}</span
			>
		</button>
	{/each}
{/snippet}

{#if enabled && posts.some(Boolean)}
	<button
		type="button"
		class="m-button m-button--variant_text m-button--size_sm"
		aria-expanded={open}
		bind:this={toggle}
		onclick={() => {
			if (open) close();
			else {
				flushSync(() => (open = true));
				input?.focus();
			}
		}}
		><span class="m-icon" aria-hidden="true">search</span>{open
			? 'Close find'
			: 'Find on this page'}</button
	>
	{#if open}
		<div class="find" role="search" aria-label="Find on this page">
			<div class="m-input__root">
				<input
					type="search"
					class="m-input__control"
					form=""
					maxlength="240"
					autocomplete="off"
					autocapitalize="none"
					spellcheck="false"
					translate="no"
					{@attach (node) => node.setAttribute('autocorrect', 'off')}
					aria-label="Find in posts and bylines"
					placeholder="Posts and bylines"
					bind:this={input}
					bind:value={query}
					oninput={() => (visit = undefined)}
					onkeydown={(event) => {
						if (event.isComposing) return;
						if (event.key === 'Enter') {
							event.preventDefault();
							step(event.shiftKey ? -1 : 1);
						} else if (event.key === 'Escape') {
							event.preventDefault();
							close();
							toggle?.focus();
						}
					}}
				/>
			</div>
			<div class="controls">
				<span role="status" class="m-field__help"
					>{term
						? `${hits.length} ${hits.length === 1 ? 'post' : 'posts'} on this page`
						: 'This page only'}</span
				>
				{@render steps(false)}
				<button
					type="button"
					class="m-button m-button--variant_text m-button--size_sm"
					disabled={!query}
					onclick={() => {
						query = '';
						visit = undefined;
						input?.focus();
					}}>Clear</button
				>
			</div>
		</div>
	{/if}
{/if}

{#snippet match(index: number)}
	{#if visit && hits[visit.at] === index}
		{#key visit}
			<div class="controls current" role="group" aria-label="Matching post">
				<span role="status">Post {visit.at + 1} of {hits.length}</span>
				{@render steps(true)}
				<button
					type="button"
					class="m-button m-button--variant_text m-button--size_sm"
					onclick={() => input?.focus()}>Back to find</button
				>
			</div>
		{/key}
	{/if}
{/snippet}

{@render children(match)}

<style>
	.find,
	.controls {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 4px;
	}
	.m-input__root {
		flex: 1 1 220px;
		min-width: 0;
	}
	.controls {
		margin-inline-start: auto;
	}
	.current {
		color: var(--accent-ink);
		font: var(--text-ui-label);
		border-bottom: 2px solid var(--accent);
	}
	.current span {
		margin-inline-end: auto;
	}
	button,
	input {
		scroll-margin-top: calc(var(--chrome-offset, 72px) + 12px);
	}
</style>
