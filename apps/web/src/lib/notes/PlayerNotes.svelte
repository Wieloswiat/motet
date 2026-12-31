<script lang="ts">
	import { page } from '$app/state';
	import { flushSync, onMount, untrack } from 'svelte';
	import { XrpcError } from '#lib/api.js';
	import { guardProse } from '#lib/member-play/leave.js';
	import { clearOnLeave } from '#lib/moderation/api.js';
	import { byteLength } from '#lib/text.js';
	import { notebook, limit, type Copy, type Change } from './client.js';

	let {
		actor,
		world,
		membersOnly = false,
		archived = false,
		concealed = false,
		recovery = false,
		onDenied
	}: {
		actor: string;
		world: string;
		membersOnly?: boolean;
		archived?: boolean;
		concealed?: boolean;
		recovery?: boolean;
		onDenied?: () => void;
	} = $props();

	let saved = $state.raw<Copy>();
	let edits = $state<string>();
	let pending = $state.raw<AbortController>();
	let compare = $state(false);
	let check = $state(false);
	let issue = $state('');
	let notice = $state('');
	let stale = $state(false);

	const locked = $derived(
		stale || page.data.sessionUnavailable || page.data.session?.did !== actor
	);

	const text = $derived(edits ?? saved?.body ?? '');
	const bytes = $derived(byteLength(text));
	const writable = $derived(!archived && !recovery);
	const confirmLeave = guardProse(() => edits !== undefined);

	const session = clearOnLeave(() => {
		stale = true;
		clear();
	});

	export function canLeave() {
		return !pending && confirmLeave();
	}

	export function isBusy() {
		return !!pending;
	}

	// Keep unsaved work only in memory. Even those edits stay out of the
	// document until a fresh, explicit read confirms the active account.
	function suspend() {
		pending?.abort();
		pending = undefined;
		saved = undefined;
		issue = '';
		notice = '';
		compare = false;
		check = false;
	}

	function clear() {
		suspend();
		edits = undefined;
	}

	onMount(() => {
		window.addEventListener('motet:changing-account', () => flushSync(clear), { signal: session });
		window.addEventListener('motet:account-check-failed', () => flushSync(suspend), {
			signal: session
		});

		return () => pending?.abort();
	});

	// A parent may replace its whole scene after a refresh without changing this notebook.
	const scope = $derived(
		locked ? undefined : JSON.stringify([actor, world, membersOnly, recovery])
	);

	$effect.pre(() => {
		if (!scope) untrack(clear);

		return clear;
	});

	$effect.pre(() => {
		if (concealed) untrack(suspend);
	});

	function edit(value: string) {
		edits = value === (saved?.body ?? '') ? undefined : value;
		notice = '';

		if (edits === undefined) compare = false;
	}

	function accept(change: Change, copy: Copy) {
		saved = copy;
		check = false;

		if (change.action === 'get') {
			if (edits !== undefined) edit(edits);
			compare = edits !== undefined;

			if (!compare) notice = copy.body ? 'Saved notes loaded.' : 'No saved notes.';
		} else {
			edits = undefined;
			notice = change.action === 'save' ? 'Notes saved.' : 'Saved notes deleted.';
		}
	}

	function failed(error?: XrpcError) {
		if (error) {
			if (error.status === 401 || error.status === 403 || error.error === 'AuthRequired') {
				window.dispatchEvent(new Event('motet:stale-account'));

				return;
			}

			if (error.status === 404 && saved) {
				issue =
					'This World is unavailable for saving. You can still copy or delete your saved notes.';

				if (membersOnly) onDenied?.();

				return;
			}
		}

		check = !!saved;

		if (!saved) issue = 'Couldn’t load your notes. Check your connection and sign-in.';
		else if (error?.status === 409)
			issue = 'Your saved notes changed. Check the latest copy before continuing.';
		else issue = 'Couldn’t confirm the change. Check the saved copy before trying again.';
	}

	async function request(change: Change) {
		if (locked || concealed || pending || document.hidden || session.aborted) return;

		if (change.action !== 'get' && (check || compare || change.revision !== saved?.revision))
			return;

		if (change.action === 'save' && (!writable || !text.trim() || bytes > limit)) return;

		if (
			change.action === 'delete' &&
			(edits !== undefined ||
				!saved?.body ||
				!window.confirm('Delete your saved notes for this World?'))
		)
			return;
		const source = scope;
		pending = new AbortController();
		const { signal } = pending;

		const active = () =>
			!signal.aborted && source === scope && !locked && !concealed && !document.hidden;

		issue = '';
		notice = '';

		try {
			const copy = await notebook(actor, world, change, signal);

			if (active()) accept(change, copy);
		} catch (error) {
			if (active()) failed(error instanceof XrpcError ? error : undefined);
		} finally {
			if (!signal.aborted) pending = undefined;
		}
	}
</script>

<svelte:document
	onvisibilitychange={() => {
		if (document.hidden) flushSync(suspend);
	}}
/>

{#if !locked && !concealed}
	<div
		class="notes"
		class:open={!!saved}
		role="group"
		aria-label="Personal notes"
		aria-busy={!!pending}
	>
		{#if saved}
			{@const revision = saved.revision}
			<div class="row">
				<strong>My notes</strong>
				<button
					class="m-button m-button--variant_text m-button--size_sm"
					type="button"
					disabled={!!pending}
					onclick={() => {
						if (canLeave()) clear();
					}}>Close notes</button
				>
			</div>
			<p>
				Only your account can open these notes. Motet encrypts them on the server, not end to end.
				Nothing saves automatically.
			</p>
			{#if !recovery}
				<details>
					<summary>Keep this World ID</summary>
					<p>Use it in Settings → Your data to recover your notes after leaving.</p>
					<bdi>{world}</bdi>
				</details>
			{/if}
			{#if archived}
				<p>
					{edits === undefined
						? 'Archived World. Copy or delete your notes here.'
						: 'Archived World. Copy your unsaved edits before leaving.'}
				</p>
			{/if}
			{#if writable || text}
				<label>
					<span
						>{writable
							? 'Notebook text'
							: edits === undefined
								? 'Saved notes'
								: 'Unsaved notes'}</span
					>
					<textarea
						rows="7"
						autocomplete="off"
						{@attach (node) => node.setAttribute('autocorrect', 'off')}
						spellcheck="false"
						translate="no"
						maxlength={limit}
						readonly={!writable || !!pending || check}
						value={text}
						oninput={(event) => edit(event.currentTarget.value)}></textarea>
				</label>
				{#if bytes > limit}<p role="alert">Shorten your notes to 65,536 bytes or fewer.</p>{/if}
			{/if}
			{#if compare}
				<p>Your edits differ from the saved copy.</p>
				{#if saved.body}<pre translate="no">{saved.body}</pre>{:else}<p>No saved notes.</p>{/if}
				<div class="row">
					<button
						class="m-button m-button--variant_outline m-button--size_sm"
						type="button"
						onclick={() => (compare = false)}>Keep my edits</button
					>
					<button
						class="m-button m-button--variant_text m-button--size_sm"
						type="button"
						onclick={() => {
							if (confirmLeave()) edit(saved?.body ?? '');
						}}>Discard my edits</button
					>
				</div>
			{:else if check}
				<button
					class="m-button m-button--variant_outline m-button--size_sm"
					type="button"
					disabled={!!pending}
					onclick={() => void request({ action: 'get' })}>Check saved notes</button
				>
			{:else}
				<div class="row">
					{#if writable}
						<button
							class="m-button m-button--variant_tonal m-button--size_sm"
							type="button"
							disabled={!!pending || edits === undefined || !text.trim() || bytes > limit}
							onclick={() => void request({ action: 'save', revision, membersOnly, body: text })}
							>Save notes</button
						>
					{/if}
					{#if saved.body}
						<button
							class="m-button m-button--variant_text m-button--tone_danger m-button--size_sm"
							type="button"
							disabled={!!pending || edits !== undefined}
							onclick={() => void request({ action: 'delete', revision })}>Delete notes</button
						>
					{/if}
				</div>
			{/if}
		{:else}
			<button
				type="button"
				class="m-button m-button--variant_outline m-button--size_sm"
				disabled={!!pending}
				onclick={() => void request({ action: 'get' })}
			>
				<span class="m-icon" aria-hidden="true">lock</span>
				{edits !== undefined ? 'Resume notes' : recovery ? 'Load notes' : 'My notes'}
			</button>
		{/if}
		{#if issue}<p role="alert">{issue}</p>
		{:else if pending || notice}<p role="status">{pending ? 'Checking notes…' : notice}</p>{/if}
	</div>
{/if}

<style>
	.notes,
	label {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 8px;
		min-width: 0;
		overflow-wrap: anywhere;
		font: var(--text-ui-meta);
	}
	.notes.open {
		width: 100%;
		padding: 12px;
		border: 1px solid var(--line);
		border-radius: var(--radius-md);
		background: var(--surface-quiet);
	}
	.row {
		display: flex;
		gap: 8px;
		flex-wrap: wrap;
		justify-content: space-between;
		align-items: center;
	}
	button {
		justify-self: start;
		min-height: 40px;
	}
	summary {
		cursor: pointer;
	}
	p,
	pre {
		margin: 0;
	}
	p {
		color: var(--ink-muted);
	}
	p[role='alert'] {
		color: var(--danger-ink);
	}
	pre,
	textarea {
		padding: 10px;
		border: 1px solid var(--line);
		border-radius: var(--radius-md);
		background: var(--surface-raised);
		color: var(--ink);
		font: var(--text-ui-body);
		white-space: pre-wrap;
		overflow-wrap: anywhere;
	}
	pre {
		max-height: 28dvh;
		overflow: auto;
	}
	textarea {
		width: 100%;
		resize: vertical;
		min-height: 120px;
	}
</style>
