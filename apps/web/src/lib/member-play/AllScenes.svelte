<script lang="ts">
	import { flushSync, tick } from 'svelte';
	import { XrpcError } from '#lib/api.js';
	import { clearOnLeave } from '#lib/moderation/api.js';
	import { chooseScene, sceneDirectory, type DirectoryPage } from './table.js';
	import type { MemberSceneChoice } from './api.js';

	let {
		actor,
		world,
		disabled,
		onselect,
		onfailure
	}: {
		actor: string;
		world: string;
		disabled: boolean;
		onselect: (choice: MemberSceneChoice) => void;
		onfailure: (world: string, fault: XrpcError | null) => void;
	} = $props();

	let page = $state.raw<DirectoryPage>();

	// Keep only the route back to recent pages. A cursor can outlive the roster it describes.
	let cursors = $state.raw<(string | undefined)[]>([undefined]);
	let pending = $state.raw<AbortController>();
	let selecting = $state(false);
	let issue = $state('');
	let query = $state('');
	let heading = $state<HTMLElement>();
	let browse = $state<HTMLButtonElement>();
	const left = clearOnLeave(clear);

	function matching(entries: DirectoryPage['entries'], filter: string) {
		if (!filter) return entries;

		return entries.filter(
			({ code, label }) =>
				code.toLowerCase().includes(filter) || label?.normalize().toLowerCase().includes(filter)
		);
	}

	export function isBusy() {
		return !!pending;
	}

	function clear() {
		pending?.abort();
		pending = undefined;
		selecting = false;
		page = undefined;
		cursors = [undefined];
		query = '';
		issue = '';
	}

	$effect(() => {
		if (actor && world) return clear;
	});

	async function close() {
		clear();
		await tick();
		browse?.focus();
	}

	async function request(
		path: (string | undefined)[] = [undefined],
		selection?: { page: DirectoryPage; choice: string }
	) {
		if (pending || disabled || document.hidden || left.aborted) return;
		const controller = new AbortController();
		const { signal } = controller;
		pending = controller;
		selecting = !!selection;
		page = undefined;
		cursors = path;
		issue = '';

		try {
			if (selection) {
				const next = await chooseScene(actor, world, signal, selection.page, selection.choice);

				if (signal.aborted || document.hidden) return;
				clear();
				onselect(next);

				return;
			}

			const { entries, cursor, next } = await sceneDirectory(actor, world, signal, path.at(-1));

			if (signal.aborted || document.hidden) return;

			if (next && path.includes(next)) throw new Error('Repeated scene cursor');

			page = {
				cursor,
				next,
				entries: entries.map(({ label, code, choice }) => ({ label, code, choice }))
			};
		} catch (error) {
			if (signal.aborted || document.hidden) return;

			const fault = error instanceof XrpcError ? error : null;

			// A failed list cannot reserve a scene. A selection can outlive its reply.
			if (selection || (fault && [401, 403, 404, 409].includes(fault.status))) {
				clear();
				onfailure(world, fault);

				return;
			}

			issue = 'Couldn’t load the scene directory. Try again.';
		} finally {
			if (!signal.aborted) pending = undefined;
		}

		await tick();
		(heading ?? browse)?.focus();
	}
</script>

<svelte:document
	onvisibilitychange={() => {
		if (document.hidden) flushSync(clear);
	}}
/>

{#snippet firstScenes()}
	{#if cursors.at(-1)}<button
			type="button"
			class="m-button m-button--variant_text"
			{disabled}
			onclick={() => request()}>First scenes</button
		>{/if}
{/snippet}

{#if page}
	{@const shown = page}
	{@const paginated = shown.cursor || shown.next}
	{@const filter = query.trim().normalize().toLowerCase()}
	{@const matches = matching(shown.entries, filter)}
	<section aria-labelledby="all-scenes">
		<header>
			<h2 tabindex="-1" bind:this={heading} id="all-scenes">All scenes</h2>
			<button
				type="button"
				class="m-button m-button--variant_text m-button--size_sm"
				{disabled}
				onclick={close}>Hide list</button
			>
		</header>
		{#if paginated || shown.entries.length > 1 || query}
			<div class="m-input__root">
				<span class="m-input__addon" data-side="start"
					><span class="m-icon" aria-hidden="true">search</span></span
				>
				<input
					class="m-input__control"
					type="search"
					aria-label="Filter scenes on this page by label or code"
					placeholder="Label or code"
					bind:value={query}
					maxlength="160"
					autocomplete="off"
					autocapitalize="off"
					autocorrect="off"
					spellcheck="false"
					{disabled}
				/>
			</div>
		{/if}
		{#if paginated || filter || !shown.entries.length}
			<p class="m-field__help" role="status">
				{#if !shown.entries.length}No scenes on this page.
				{:else if !matches.length}No matches on this page.
				{:else if filter}{matches.length} of {shown.entries.length} on this page.
				{:else}Filters this page only.{/if}
			</p>
		{/if}
		{#each matches as entry (entry.choice)}
			<button
				type="button"
				class="m-page__navItem row"
				{disabled}
				onclick={() => request(undefined, { page: shown, choice: entry.choice })}
			>
				<span class="m-icon" aria-hidden="true">forum</span>
				<span><bdi>{entry.label || 'Unnamed scene'}</bdi> · <code>{entry.code}</code></span>
				<span class="m-icon" aria-hidden="true">chevron_right</span>
			</button>
		{/each}
		{#if paginated}
			<div class="steps">
				{@render firstScenes()}
				{#if cursors.length > 1}<button
						type="button"
						class="m-button m-button--variant_outline"
						{disabled}
						onclick={() => request(cursors.slice(0, -1))}>Previous scenes</button
					>{/if}
				{#if shown.next}<button
						type="button"
						class="m-button m-button--variant_outline"
						{disabled}
						onclick={() => request([...cursors.slice(-63), shown.next])}>More scenes</button
					>{/if}
			</div>
		{/if}
	</section>
{:else if pending}
	<div class="steps">
		<span role="status">Checking scenes…</span>
		{#if !selecting}<button type="button" class="m-button m-button--variant_text" onclick={close}
				>Cancel</button
			>{/if}
	</div>
{:else}
	{#if issue}<p role="alert">{issue}</p>{/if}
	<div class="steps">
		{@render firstScenes()}
		<button
			bind:this={browse}
			type="button"
			class="m-button m-button--variant_outline"
			{disabled}
			onclick={() => request(cursors)}
			>{cursors.at(-1) ? 'Retry this page' : 'Browse all scenes'}</button
		>
	</div>
{/if}

<style>
	section {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 8px;
		width: 100%;
	}
	header {
		justify-content: space-between;
	}
	.row {
		display: grid;
		grid-template-columns: auto minmax(0, 1fr) auto;
		gap: 12px;
		padding-block: 12px;
		align-items: center;
		text-align: start;
		white-space: normal;
		overflow-wrap: anywhere;
		height: auto;
		border-bottom: 1px solid var(--line);
	}
	code {
		font-size: 0.875em;
		color: var(--ink-muted);
	}
	header,
	.steps {
		display: flex;
		align-items: center;
		flex-wrap: wrap;
		gap: 8px;
	}
	h2 {
		font: 600 18px/24px var(--font-ui);
		scroll-margin-top: var(--chrome-offset, 72px);
	}
</style>
