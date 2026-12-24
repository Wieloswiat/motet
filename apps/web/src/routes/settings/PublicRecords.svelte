<script lang="ts">
	import { flushSync, onDestroy } from 'svelte';
	import { XrpcError } from '#lib/api.js';
	import RenewSession from '#lib/components/RenewSession.svelte';
	import { browserAccounts } from '#lib/components/accounts.js';
	import { localPreferences } from '#lib/motet/local-preferences.svelte.js';
	import {
		collections,
		createdAt,
		exportPage,
		readPage,
		removeEntry,
		textOf,
		type Collection,
		type Entry,
		type Page
	} from './public-records.js';

	let {
		did,
		onremoving
	}: { did: string; onremoving?: (uri: string, request: Promise<void>) => void } = $props();

	const id = $props.id();
	const formats = ['Markdown', 'JSON'] as const;
	const preferences = localPreferences();
	const controller = new AbortController();
	const { signal } = controller;
	let collection = $state.raw<Collection>(collections[0]);
	let page = $state.raw<Page>();
	let cursor = $state<string>();
	let pageNumber = $state(1);
	let busy = $state(false);
	let status = $state('');
	let renew = $state(false);
	let issue = $state('');
	let dialog = $state<HTMLDialogElement>();
	let selected = $state.raw<Entry>();
	let confirmed = $state(false);
	let downloadUrl: string | undefined;

	function release() {
		if (downloadUrl) URL.revokeObjectURL(downloadUrl);
		downloadUrl = undefined;
	}

	onDestroy(() => {
		controller.abort();
		release();
	});

	function reset(start?: string, position = 1) {
		release();
		page = undefined;
		cursor = start;
		pageNumber = position;
		renew = false;
		status = '';
		issue = '';
	}

	async function load(start?: string, position?: number) {
		if (busy || signal.aborted) return;
		busy = true;
		reset(start, position);
		status = 'Loading records…';

		try {
			const result = await readPage(did, collection, cursor, signal);

			if (signal.aborted) return;
			page = result;
		} catch (error) {
			renew = error instanceof XrpcError && error.error === 'OAuthSessionRequired';

			if (!renew)
				issue = 'Could not load this page. Check your account and connection, then try again.';
		} finally {
			status = '';
			busy = false;
		}
	}

	async function download(format: 'JSON' | 'Markdown') {
		if (busy || !page?.records.length || signal.aborted) return;
		busy = true;
		issue = '';
		status = 'Checking account…';

		try {
			const [active] = await browserAccounts(signal);

			if (signal.aborted) return;

			if (active?.did !== did) {
				reset();
				issue = 'Your account changed. Reload Settings to continue.';

				return;
			}

			const file = exportPage(collection, page.records, pageNumber, format);
			const link = document.createElement('a');
			release();
			const url = URL.createObjectURL(file);
			downloadUrl = url;
			link.href = url;
			const ext = format === 'JSON' ? 'json' : 'md';
			link.download = `motet-public-${collection.label.toLowerCase()}-${pageNumber}.${ext}`;
			window.setTimeout(() => {
				if (downloadUrl === url) release();
			}, 1000);
			link.click();
		} catch {
			issue = 'Could not start the download. Check your account and try again.';
		} finally {
			status = '';
			busy = false;
		}
	}

	function review(record: Entry) {
		if (!dialog || signal.aborted) return;
		flushSync(() => {
			selected = record;
			confirmed = false;
		});
		dialog.showModal();
		dialog.scrollTop = 0;
	}

	async function discard() {
		if (
			!dialog?.open ||
			!selected ||
			!confirmed ||
			!page?.records.includes(selected) ||
			busy ||
			signal.aborted
		)
			return;
		const record = selected;
		dialog.close();
		busy = true;
		issue = '';
		status = 'Deleting record…';

		try {
			const request = removeEntry(did, record, signal);
			onremoving?.(record.uri, request);
			await request;

			if (signal.aborted) return;
			page = { ...page, records: page.records.filter((item) => item !== record) };
			status = 'Your account host no longer has this record. Motet may take a moment to update.';
		} catch (error) {
			// A lost receipt may follow a successful deletion. Require another read and review.
			page = undefined;
			status = '';

			if (error instanceof XrpcError && error.error === 'OAuthSessionRequired') renew = true;
			else if (error instanceof XrpcError && error.error === 'RecordConflict')
				issue = 'This record changed. Refresh the page to review the new version.';
			else if (error instanceof XrpcError && error.error === 'RecordPending')
				issue = 'This post is still being published. Wait and refresh the page.';
			else issue = 'Could not confirm deletion. Refresh the page to check before trying again.';
		} finally {
			busy = false;
		}
	}
</script>

<section aria-labelledby="{id}-title" aria-busy={busy}>
	<h3 id="{id}-title">Public Motet records</h3>
	<p>
		Review or delete individual records, including posts that never appeared in a scene. Downloads
		cover one page at a time, without private play, account settings or image files.
	</p>
	<div class="row">
		<select
			class="m-field__control"
			aria-label="Record type"
			value={collection.id}
			onchange={(event) => {
				const option = collections.find(({ id }) => id === event.currentTarget.value);
				if (option) {
					collection = option;
					reset();
				}
			}}
			disabled={busy}
		>
			{#each collections as option (option.id)}<option value={option.id}>{option.label}</option
				>{/each}
		</select>
		<button
			class="m-button m-button--variant_outline"
			type="button"
			disabled={busy}
			onclick={() => load(cursor, pageNumber)}
		>
			<span class="m-icon" aria-hidden="true">{page || issue ? 'refresh' : 'data_object'}</span>
			{page || issue ? 'Refresh page' : 'View public records'}
		</button>
	</div>
	{#if status}<p role="status">{status}</p>{/if}
	{#if renew}
		<p role="alert">
			Your account host changed. Update permissions and review the current records.
		</p>
		<RenewSession actor={did} disabled={busy} />
	{:else if issue}<p role="alert">{issue}</p>{/if}
	{#if page}
		<div class="row">
			<div>
				<strong
					>Page {pageNumber} · {page.records.length}
					{page.records.length === 1 ? 'record' : 'records'}</strong
				>
				{#if page.records.length}<p>Markdown for text, JSON for full records.</p>{/if}
			</div>
			{#if page.records.length}
				<div class="actions">
					{#each formats as format (format)}
						<button
							class="m-button m-button--variant_tonal m-button--size_sm"
							type="button"
							disabled={busy}
							aria-label={`Download page as ${format}`}
							onclick={() => download(format)}
						>
							<span class="m-icon" aria-hidden="true">download</span>{format}
						</button>
					{/each}
				</div>
			{/if}
		</div>
		{#each page.records as entry, index (entry.uri)}
			{@const date = createdAt(entry)}
			<div class="row">
				<div>
					<div class="preview" dir="auto">{textOf(entry) || entry.uri}</div>
					{#if date}<p>{preferences.dateLabel(date)}</p>{/if}
				</div>
				<button
					class="m-button m-button--variant_outline m-button--size_sm"
					type="button"
					aria-label="Review record {index + 1}"
					disabled={busy}
					onclick={() => review(entry)}>Review</button
				>
			</div>
		{/each}
	{/if}
	{#if cursor || page?.cursor}
		<div class="actions paging">
			{#if cursor}<button
					class="m-button m-button--variant_text m-button--size_sm"
					type="button"
					disabled={busy}
					onclick={() => load()}>First page</button
				>{/if}
			{#if page?.cursor}<button
					class="m-button m-button--variant_outline m-button--size_sm"
					type="button"
					disabled={busy}
					onclick={() => load(page?.cursor, pageNumber + 1)}
					>Next page<span class="m-icon" aria-hidden="true">arrow_forward</span></button
				>{/if}
		</div>
	{/if}
</section>

<dialog
	class="m-dialog__root"
	bind:this={dialog}
	aria-labelledby="{id}-review"
	onclose={(event) => {
		if (!event.currentTarget.open) selected = undefined;
	}}
>
	<h3 class="m-dialog__title" id="{id}-review">Review public record</h3>
	{#if selected}
		<p class="prose" dir="auto">{textOf(selected)}</p>
		<div class="m-dialog__body">
			<p><strong>Record</strong> <bdi>{selected.uri}</bdi></p>
			<p><strong>Version</strong> <bdi>{selected.cid}</bdi></p>
			<details>
				<summary>Full record</summary>
				<pre>{JSON.stringify(selected.value, null, 2)}</pre>
			</details>
		</div>
		<div class="m-alert__root m-alert__root--tone_danger m-alert__root--variant_inline">
			<span class="m-icon m-alert__icon m-alert__icon--tone_danger" aria-hidden="true">delete</span>
			<div class="m-alert__content">
				<p class="m-alert__title">Delete this public record?</p>
				<div class="m-alert__description">
					Your account and other records stay. Quotes and public copies may remain.
				</div>
				<label
					><input type="checkbox" bind:checked={confirmed} /> I understand this can’t be undone.</label
				>
			</div>
		</div>
		<div class="m-dialog__actions">
			<button class="m-button m-button--variant_text" type="button" onclick={() => dialog?.close()}
				>Cancel</button
			>
			<button
				class="m-button m-button--variant_filled m-button--tone_danger"
				type="button"
				disabled={!confirmed || busy}
				onclick={discard}>Delete permanently</button
			>
		</div>
	{/if}
</dialog>

<style>
	section {
		max-width: 640px;
		overflow-wrap: anywhere;
	}
	section h3 {
		margin: 0;
		font: var(--text-ui-title);
	}
	section p {
		margin: 4px 0 0;
		color: var(--ink-muted);
		font: var(--text-ui-meta);
	}
	section [role='alert'] {
		color: var(--danger-ink);
	}
	.row,
	.actions {
		display: flex;
		align-items: center;
		flex-wrap: wrap;
		gap: 8px;
	}
	.row {
		gap: 12px 20px;
		justify-content: space-between;
		padding-block: 16px;
		border-bottom: 1px solid var(--line);
	}
	.row > div:first-child {
		flex: 1 1 160px;
		min-width: 0;
	}
	select {
		width: min(230px, 100%);
	}
	.preview {
		display: -webkit-box;
		-webkit-box-orient: vertical;
		-webkit-line-clamp: 2;
		line-clamp: 2;
		overflow: hidden;
	}
	.paging {
		padding-block: 12px;
		justify-content: end;
	}
	dialog {
		margin: auto;
		overflow-wrap: anywhere;
	}
	dialog .prose,
	pre {
		white-space: pre-wrap;
		max-height: 32dvh;
		overflow: auto;
		margin: 16px 0;
	}
	.prose {
		font: 16px/1.5 var(--font-reading);
	}
	pre {
		font-size: 13px;
	}
	.m-alert__root {
		margin-top: 16px;
	}
	label {
		display: flex;
		align-items: baseline;
		gap: 8px;
		margin-top: 12px;
	}
</style>
