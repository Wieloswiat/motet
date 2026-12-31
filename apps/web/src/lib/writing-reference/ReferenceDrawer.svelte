<script lang="ts">
	import { beforeNavigate } from '$app/navigation';
	import { page } from '$app/state';
	import { flushSync, onDestroy, onMount, tick } from 'svelte';
	import { XrpcError } from '#lib/api.js';
	import { onSafetyChange } from '#lib/inbox/resource.svelte.js';
	import { clearOnLeave, filters } from '#lib/moderation/api.js';
	import { read, type Detail, type Index, type Row, type Scope, type Shelf } from './sources.js';

	let {
		actor,
		world,
		audience,
		speaker,
		disabled,
		onreturn,
		oninsert,
		onquote,
		ondenied
	}: Scope & {
		speaker?: string;
		disabled: boolean;
		onreturn: () => void;
		oninsert: (detail: Detail) => void;
		onquote: (text: string) => void;
		ondenied?: (error: XrpcError) => void;
	} = $props();

	let panel: HTMLDialogElement;
	const quoteNote = $props.id();
	let content: HTMLElement;
	let shelf = $state<Shelf>('sheets');
	let index = $state.raw<Index>();
	let detail = $state.raw<Detail>();
	let cursor = $state<string>();
	let search = $state('');
	let pending = $state.raw<AbortController>();
	let issue = $state('');
	let stale = $state(false);

	const session = clearOnLeave(() => {
		stale = true;
		clear();
	});

	const locked = $derived(
		disabled || stale || page.data.sessionUnavailable || page.data.session?.did !== actor
	);

	const members = $derived(audience === 'members');
	const term = $derived(search.trim().normalize().toLowerCase());

	const matches = $derived(
		index?.rows.filter(({ title, caption }) =>
			`${title} ${caption}`.normalize().toLowerCase().includes(term)
		)
	);

	beforeNavigate(clear);

	onDestroy(() => pending?.abort());

	onMount(() => {
		window.addEventListener('motet:changing-account', clear, { signal: session });
		window.addEventListener('motet:account-check-failed', clear, { signal: session });

		return onSafetyChange(clear);
	});

	$effect(() => {
		if (locked) clear();
	});

	function clear() {
		pending?.abort();
		pending = undefined;
		index = undefined;
		detail = undefined;
		cursor = undefined;
		search = '';
		issue = '';
		panel?.close();
	}

	function dismiss() {
		clear();

		if (!locked && !document.hidden) onreturn();
	}

	function open(next: Shelf) {
		if (locked || document.hidden) return;
		search = '';
		shelf = next;

		if (!panel.open) panel.showModal();
		void load();
	}

	async function load(after?: string, item?: Row, action?: 'insert' | number) {
		if (locked || document.hidden || !panel.open) return;
		pending?.abort();
		pending = new AbortController();
		const { signal } = pending;
		const current = () => !signal.aborted && !locked && !document.hidden && panel?.open;
		index = undefined;
		detail = undefined;
		issue = '';

		try {
			const safety = await filters({ actor, action: 'get' }, signal);

			if (!current()) return;

			// Use the latest authorized response, never a cached directory or a historical byline.
			const result = await read({
				actor,
				world,
				audience,
				shelf,
				cursor: after,
				item,
				signal,
				filters: safety
			});

			if (!current()) return;

			// Public queries can outlive a session or a change to the reader's filters.
			// Members-only reads already check the session again before releasing data.
			if (!members) {
				const latest = await filters({ actor, action: 'get' }, signal);

				if (!current()) return;

				if (latest.revision !== safety.revision) throw new Error('Safety settings changed');
			}

			if ('rows' in result) {
				index = result;
				cursor = after;
			} else if (action !== undefined) {
				clear();

				if (action === 'insert') oninsert(result);
				else onquote(result.facts[action].value);

				return;
			} else detail = result;
		} catch (error) {
			if (!current()) return;
			search = '';
			cursor = undefined;

			if (error instanceof XrpcError) {
				if (error.status === 401 || error.error === 'AuthRequired') {
					window.dispatchEvent(new Event('motet:stale-account'));

					return;
				}

				if (members && (error.status === 403 || error.error === 'ConsentRequired'))
					ondenied?.(error);
			}

			issue = item
				? 'This entry changed or is unavailable. Your draft is unchanged.'
				: 'Couldn’t open this list. Check your connection and access.';
		} finally {
			if (current()) {
				pending = undefined;
				await tick();

				if (current()) {
					content.scrollTop = 0;
					content.focus();
				}
			}
		}
	}
</script>

<svelte:document
	onvisibilitychange={() => {
		if (document.hidden) flushSync(clear);
	}}
/>

<div class="triggers" role="group" aria-label="Writing references">
	<button
		type="button"
		class="m-button m-button--variant_text m-button--size_sm"
		disabled={locked}
		aria-haspopup="dialog"
		onclick={() => open('sheets')}
		><span class="m-icon" aria-hidden="true">badge</span>Sheets</button
	>
	<button
		type="button"
		class="m-button m-button--variant_text m-button--size_sm"
		disabled={locked}
		aria-haspopup="dialog"
		onclick={() => open('lore')}
		><span class="m-icon" aria-hidden="true">menu_book</span>Lore</button
	>
</div>
<dialog
	bind:this={panel}
	aria-label="Writing references"
	oncancel={(event) => {
		event.preventDefault();
		dismiss();
	}}
>
	<header>
		<button
			class="m-button m-button--variant_text m-button--size_sm"
			type="button"
			onclick={dismiss}
			><span class="m-icon" aria-hidden="true">arrow_back</span>Return to draft</button
		>
		<span class="m-field__help">{members ? 'Members only' : 'Public'}</span>
	</header>
	<div class="tabs" role="group" aria-label="Browse">
		<button type="button" aria-pressed={shelf === 'sheets'} onclick={() => open('sheets')}
			>Sheets</button
		>
		{#if !members}<button type="button" aria-pressed={shelf === 'mine'} onclick={() => open('mine')}
				>My sheets</button
			>{/if}
		<button type="button" aria-pressed={shelf === 'lore'} onclick={() => open('lore')}>Lore</button>
	</div>
	<section bind:this={content} tabindex="-1" aria-label="Reference entries" aria-busy={!!pending}>
		{#if pending}<p role="status">Checking access…</p>
		{:else if issue}
			<p role="alert">{issue}</p>
			<button type="button" class="m-button m-button--variant_outline" onclick={() => open(shelf)}
				>Reload list</button
			>
		{:else if detail}
			{@const entry = detail}
			<button
				type="button"
				class="m-button m-button--variant_text m-button--size_sm"
				onclick={() => load(cursor)}
				><span class="m-icon" aria-hidden="true">arrow_back</span>Back to list</button
			>
			<h2 dir="auto">{entry.row.title}</h2>
			{#if entry.row.caption}<p class="m-field__help"><bdi>{entry.row.caption}</bdi></p>{/if}
			<button
				type="button"
				class="m-button m-button--variant_outline"
				onclick={() => load(undefined, entry.row, 'insert')}
			>
				<span class="m-icon" aria-hidden="true">{members ? 'add' : 'link'}</span>{members
					? 'Insert name'
					: 'Insert reference link'}
			</button>
			<p id={quoteNote} class="m-field__help">
				Quoting copies the first line into your post. It stays if the original changes or is
				deleted.
				{#if shelf === 'lore'}Excerpts omit spoilers.{/if}
			</p>
			<dl>
				{#each entry.facts as fact, i (i)}
					<div>
						<dt>
							<bdi>{fact.label}</bdi>
							<button
								class="m-button m-button--variant_text m-button--size_sm"
								type="button"
								aria-label="Quote {fact.label}"
								aria-describedby={quoteNote}
								title="Quote the first line"
								onclick={() => load(undefined, entry.row, i)}
								><span class="m-icon" aria-hidden="true">format_quote</span>Quote</button
							>
						</dt>
						<dd dir="auto">{fact.value}</dd>
					</div>
				{:else}<p>No further details.</p>{/each}
			</dl>
		{:else if index && matches}
			<div class="m-input__root">
				<span class="m-input__addon" data-side="start"
					><span class="m-icon" aria-hidden="true">search</span></span
				>
				<input
					class="m-input__control"
					type="search"
					form=""
					enterkeyhint="done"
					spellcheck="false"
					autocomplete="off"
					autocapitalize="none"
					maxlength="240"
					bind:value={search}
					aria-label="Find on this page"
					placeholder={shelf === 'lore' ? 'Find a page' : 'Find a character on this page'}
					onkeydown={(event) => {
						if (event.key === 'Enter' && !event.isComposing) {
							event.preventDefault();
							event.currentTarget.blur();
						}
					}}
				/>
			</div>
			{#each matches as row (`${row.author}:${row.id}`)}
				<button type="button" class="row" onclick={() => load(undefined, row)}>
					<span
						><bdi>{row.title}</bdi><small
							><bdi>{row.caption}</bdi>
							{#if row.author === actor && speaker === row.id}
								· Speaking{/if}</small
						></span
					>
					<span class="m-icon" aria-hidden="true">chevron_right</span>
				</button>
			{:else}<p role="status">
					{term ? 'No matches on this page.' : 'No entries to show here.'}
				</p>{/each}
			{#if cursor}<button
					type="button"
					class="m-button m-button--variant_text"
					onclick={() => load()}>First page</button
				>{/if}
			{#if index.cursor}<button
					type="button"
					class="m-button m-button--variant_text"
					onclick={() => load(index?.cursor)}>Next page</button
				>{/if}
		{/if}
	</section>
</dialog>

<style>
	.triggers,
	header,
	dt,
	.tabs,
	.row {
		display: flex;
		align-items: center;
		gap: 8px;
		flex-wrap: wrap;
	}
	.triggers {
		padding-inline: 12px;
		border-top: 1px solid var(--line);
	}
	dialog {
		position: fixed;
		inset: 0 0 0 auto;
		margin: 0;
		padding: 0;
		width: min(420px, 100%);
		height: 100dvh;
		max-height: none;
		max-width: none;
		border: 0;
		background: var(--surface-raised);
		color: var(--ink);
		box-shadow: var(--elevation-4);
		overflow-wrap: anywhere;
		overscroll-behavior: contain;
	}
	dialog::backdrop {
		background: var(--scrim);
	}
	dialog:modal {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		grid-template-rows: auto auto minmax(0, 1fr);
	}
	button {
		min-height: 44px;
	}
	header,
	dt,
	.row {
		justify-content: space-between;
	}
	header {
		padding: max(8px, env(safe-area-inset-top)) 16px 4px 8px;
	}
	.tabs {
		padding-inline: 16px;
		border-bottom: 1px solid var(--line);
	}
	.tabs button,
	.row {
		color: inherit;
		border: 0;
		background: none;
		cursor: pointer;
		font: 400 15px/21px var(--font-ui);
	}
	.tabs button {
		font-weight: 600;
		color: var(--ink-muted);
		padding-inline: 8px;
	}
	.tabs [aria-pressed='true'] {
		color: var(--accent-ink);
		box-shadow: inset 0 -3px var(--accent);
	}
	section {
		overflow: auto;
		overscroll-behavior: contain;
		padding: 16px 20px max(16px, env(safe-area-inset-bottom));
		outline-offset: -3px;
	}
	.row {
		width: 100%;
		text-align: start;
		border-bottom: 1px solid var(--line);
		padding: 12px 4px;
		flex-wrap: nowrap;
	}
	.row:hover,
	.tabs button:hover {
		background: var(--surface-quiet);
	}
	.row > span:first-child {
		min-width: 0;
	}
	small {
		display: block;
		color: var(--ink-muted);
		font: 400 13px/18px var(--font-ui);
	}
	input {
		font-size: 16px;
		min-height: 44px;
	}
	h2 {
		font: 600 26px/1.2 var(--font-display);
		margin: 12px 0;
	}
	section > p {
		margin: 8px 0 16px;
	}
	dl {
		margin-top: 16px;
	}
	dt {
		border-top: 1px solid var(--line);
		font: 600 14px/20px var(--font-ui);
		color: var(--ink-muted);
	}
	dd {
		margin: 0 0 16px;
		white-space: pre-wrap;
		font: 400 calc(16px * var(--text-scale, 1)) / 1.6 var(--font-reading);
	}
</style>
