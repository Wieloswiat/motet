<script lang="ts">
	import { onDestroy, tick } from 'svelte';
	import { XrpcError } from '#lib/api.js';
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

	const controller = new AbortController();
	const { signal } = controller;
	let page = $state.raw<DirectoryPage>();
	let busy = $state(false);
	let issue = $state('');
	let heading = $state<HTMLElement>();

	export function isBusy() {
		return busy;
	}

	onDestroy(() => controller.abort());

	async function request(cursor?: string, selection?: { page: DirectoryPage; choice: string }) {
		if (busy || disabled || document.hidden || signal.aborted) return;
		page = undefined;
		busy = true;
		issue = '';

		try {
			if (selection) {
				const next = await chooseScene(actor, world, signal, selection.page, selection.choice);

				if (!signal.aborted && !document.hidden) onselect(next);

				return;
			}

			const next = await sceneDirectory(actor, world, signal, cursor);

			if (signal.aborted || document.hidden) return;
			page = next;
			await tick();
			heading?.focus();
		} catch (error) {
			if (signal.aborted) return;

			const fault = error instanceof XrpcError ? error : null;

			// A failed list cannot reserve a scene. A selection can outlive its reply.
			if (selection || (fault && [401, 403, 404, 409].includes(fault.status)))
				onfailure(world, fault);
			else issue = 'Couldn’t load the scene directory. Try again.';
		} finally {
			if (!signal.aborted) busy = false;
		}
	}
</script>

{#if page}
	{@const shown = page}
	<section aria-labelledby="all-scenes">
		<h2 tabindex="-1" bind:this={heading} id="all-scenes">All scenes</h2>
		{#each shown.entries as entry (entry.choice)}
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
		{:else}
			<p>No scenes on this page.</p>
		{/each}
		<div class="steps">
			{#if shown.cursor}<button
					type="button"
					class="m-button m-button--variant_text"
					{disabled}
					onclick={() => request()}>First scenes</button
				>{/if}
			{#if shown.next}<button
					type="button"
					class="m-button m-button--variant_outline"
					{disabled}
					onclick={() => request(shown.next)}>More scenes</button
				>{/if}
		</div>
	</section>
{:else}
	<button
		type="button"
		class="m-button m-button--variant_outline"
		disabled={disabled || busy}
		onclick={() => request()}>{busy ? 'Checking scenes…' : 'Browse all scenes'}</button
	>
	{#if issue}<p role="alert">{issue}</p>{/if}
{/if}

<style>
	section {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 8px;
		width: 100%;
	}
	.row {
		display: grid;
		grid-template-columns: auto minmax(0, 1fr) auto;
		gap: 12px;
		padding-block: 12px;
		align-items: center;
		text-align: start;
		white-space: normal;
		height: auto;
		border-bottom: 1px solid var(--line);
	}
	code {
		font-size: 0.875em;
		color: var(--ink-muted);
	}
	.steps {
		display: flex;
		flex-wrap: wrap;
		gap: 8px;
	}
	h2 {
		font: 600 18px/24px var(--font-ui);
		scroll-margin-top: var(--chrome-offset, 72px);
	}
</style>
