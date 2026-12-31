<script lang="ts">
	import { beforeNavigate } from '$app/navigation';
	import { onMount } from 'svelte';
	import { XrpcError } from '#lib/api.js';
	import { clearOnLeave } from '#lib/moderation/api.js';
	import { byteLength } from '#lib/text.js';
	import { memberDraft, type DraftAction, type SavedDraft } from './draft.js';

	let {
		actor,
		id,
		body,
		archived,
		closed = false,
		readerBusy = false,
		onrestore,
		ondenied
	}: {
		actor: string;
		id: string;
		body: string;
		archived: boolean;
		closed?: boolean;
		readerBusy?: boolean;
		onrestore: (text: string) => void;
		ondenied?: (id: string, code: string, status: number) => void;
	} = $props();

	const readOnly = $derived(archived || closed);
	let saved = $state.raw<SavedDraft>();
	let pending = $state.raw<AbortController>();
	const disabled = $derived(readerBusy || !!pending);
	let decision = $state.raw<{ action: DraftAction['action']; text: string }>();
	const confirming = $derived(decision?.text === body ? decision.action : undefined);
	let notice = $state('');
	let issue = $state('');
	let needsLoad = $state(false);
	const session = clearOnLeave(clear);

	beforeNavigate(clear);

	onMount(() => window.addEventListener('motet:changing-account', clear, { signal: session }));

	export function isBusy() {
		return !!pending || !!confirming;
	}

	export function matches(text: string) {
		return !pending && saved?.body === text;
	}

	export function clear() {
		if (pending) needsLoad = true;
		pending?.abort();
		pending = undefined;
		saved = undefined;
		decision = undefined;
		issue = needsLoad ? 'Load your draft to check before trying again.' : '';
		notice = '';
	}

	function restore(text: string) {
		decision = undefined;
		notice = 'Draft loaded. Nothing posted.';
		onrestore(text);
	}

	function choose(action: DraftAction['action']) {
		if (disabled || session.aborted || document.hidden || (needsLoad && action !== 'get')) return;

		if (readOnly && action === 'save') return;
		issue = '';
		notice = '';

		if (action === 'save' && (!body.trim() || byteLength(body) > 65_536)) {
			issue = body.trim() ? 'Shorten the text before saving.' : 'Write something before saving.';

			return;
		}

		if (action !== 'get' && saved) {
			decision = { action, text: body };
		} else if (action === 'get') {
			void request({ action });
		} else if (action === 'save') {
			void request({ action, body });
		}
	}

	function confirmDraft() {
		if (!saved || !confirming || disabled || session.aborted || document.hidden) return;

		if (readOnly && confirming !== 'delete') return;
		const { revision } = saved;

		if (confirming === 'get') restore(saved.body);
		else if (confirming === 'save') void request({ action: 'save', revision, body });
		else void request({ action: 'delete', revision });
	}

	function failed(error?: XrpcError) {
		saved = undefined;
		needsLoad = true;
		issue = 'Couldn’t confirm the draft. Load it to check before trying again.';

		if (!error) return;

		if (error.status === 409) {
			issue = 'The saved draft changed. Load it to compare with your text.';
		} else if (error.status === 401 || ['AuthRequired', 'Forbidden'].includes(error.error)) {
			window.dispatchEvent(new Event('motet:stale-account'));
		} else if (
			[403, 404].includes(error.status) ||
			['ConsentRequired', 'NotSupported'].includes(error.error)
		) {
			ondenied?.(id, error.error, error.status);
		}
	}

	async function request(change: DraftAction) {
		decision = undefined;
		pending = new AbortController();
		const signal = AbortSignal.any([session, pending.signal]);
		const before = body;

		try {
			const result = await memberDraft(actor, id, change, signal);

			if (signal.aborted || document.hidden) return;

			needsLoad = false;
			saved = result;

			if (change.action === 'save') notice = 'Draft saved. Nothing posted.';
			else if (change.action === 'delete') notice = 'Saved draft deleted.';
			else if (!result) notice = 'No saved draft.';
			else if (!readOnly) {
				if (body === result.body || (!body && !before)) restore(result.body);
				else decision = { action: 'get', text: body };
			}
		} catch (error) {
			if (!signal.aborted && !document.hidden)
				failed(error instanceof XrpcError ? error : undefined);
		} finally {
			if (!signal.aborted) pending = undefined;
		}
	}
</script>

<svelte:document
	onvisibilitychange={() => {
		if (document.hidden) clear();
	}}
/>

<div class="draft" role="group" aria-label="Protected draft" aria-busy={!!pending}>
	<p id="private-draft-note" class="m-field__help">
		{#if readOnly}
			{archived ? 'This World is archived.' : 'This scene is closed.'} You can load your saved draft to
			copy or delete it.
		{:else}
			Save one draft per scene for your account. Motet encrypts just the text on the server. Nothing
			saves automatically. Posting keeps your copy.
		{/if}
	</p>
	{#if readOnly && saved && !pending}
		<label for="saved-draft-text">Saved draft text</label>
		<textarea
			id="saved-draft-text"
			class="m-composer__editor"
			rows="8"
			readonly
			autocomplete="off"
			spellcheck="false"
			value={saved.body}
			onfocus={(event) => event.currentTarget.select()}></textarea>
	{/if}
	{#if confirming && saved}
		{#if !readOnly}
			<p>Saved text</p>
			<pre>{saved.body}</pre>
		{/if}
		{#if confirming === 'get'}
			<p>Replace your editor text with this draft? Your posting choices won’t change.</p>
		{:else if confirming === 'save'}
			<p>Replace this saved draft with your editor text?</p>
		{:else}
			<p>Delete this saved draft from your account?</p>
			{#if !readOnly}<p>Your editor text won’t change.</p>{/if}
		{/if}
		<div class="actions">
			<button
				class="m-button m-button--variant_outline m-button--size_sm"
				type="button"
				onclick={confirmDraft}
				{disabled}
			>
				{confirming === 'get'
					? 'Replace editor text'
					: confirming === 'save'
						? 'Replace saved draft'
						: 'Confirm deletion'}
			</button>
			<button
				class="m-button m-button--variant_text m-button--size_sm"
				type="button"
				onclick={() => (decision = undefined)}
			>
				{confirming === 'get' ? 'Keep editor text' : 'Cancel'}
			</button>
		</div>
	{:else}
		<div class="actions">
			{#if !readOnly}
				<button
					type="button"
					class="m-button m-button--variant_outline m-button--size_sm"
					disabled={disabled || needsLoad}
					onclick={() => choose('save')}>Save draft</button
				>
			{/if}
			<button
				type="button"
				class="m-button m-button--variant_text m-button--size_sm"
				{disabled}
				onclick={() => choose('get')}>Load draft</button
			>
			{#if saved}
				<button
					type="button"
					class="m-button m-button--variant_text m-button--size_sm"
					{disabled}
					onclick={() => choose('delete')}>Delete saved draft</button
				>
			{/if}
		</div>
		{#if issue}
			<p role="alert">{issue}</p>
		{:else if notice || pending || saved}
			<p role="status">
				{pending
					? 'Checking draft…'
					: !readOnly && saved && saved.body !== body
						? 'Editor text differs from the saved draft.'
						: notice || (readOnly ? 'Draft loaded.' : 'Editor matches the last saved draft.')}
			</p>
		{/if}
	{/if}
</div>

<style>
	.draft {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 8px;
		padding: 12px 16px;
		border-block-start: 1px solid var(--line);
		font: var(--text-ui-meta);
	}
	.actions {
		display: flex;
		flex-wrap: wrap;
		gap: 8px;
	}
	pre,
	p {
		margin: 0;
	}
	textarea {
		border: 1px solid var(--line);
		border-radius: var(--radius-md);
		resize: vertical;
	}
	pre {
		white-space: pre-wrap;
		overflow-wrap: anywhere;
		max-height: 25dvh;
		overflow: auto;
		padding: 8px;
		background: var(--surface-quiet);
	}
	[role='alert'] {
		color: var(--danger-ink);
	}
	@container composer (max-width: 600px) {
		.m-button {
			min-height: 44px;
		}
	}
</style>
