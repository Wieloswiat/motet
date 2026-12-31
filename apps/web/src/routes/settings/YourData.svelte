<script lang="ts">
	import { resolve } from '$app/paths';
	import { flushSync, onMount } from 'svelte';
	import { browserAccounts } from '#lib/components/accounts.js';
	import PlayerNotes from '#lib/notes/PlayerNotes.svelte';
	import { clearPlaces, type Place } from '../w/[world]/play/reading.js';
	import { changeDraft, draftKey, DraftConflict } from '../w/[world]/play/[scene]/public-draft.js';
	import { exportRecords, localRecords, type LocalRecords } from './local-records.js';
	import PublicRecords from './PublicRecords.svelte';

	let {
		did,
		onremoving
	}: { did: string; onremoving?: (uri: string, request: Promise<void>) => void } = $props();

	let records = $state.raw<LocalRecords>();
	let busy = $state(false);
	let issue = $state('');
	let status = $state('');
	let pending: AbortController | undefined;
	let generation = $state(0);
	let notebook = $state('');

	function reset() {
		pending?.abort();
		busy = false;
		issue = '';
		status = '';
		records = undefined;
	}

	onMount(() => {
		const controller = new AbortController();
		const { signal } = controller;

		function clearAccount() {
			flushSync(() => {
				reset();
				notebook = '';
				generation++;
			});
		}

		for (const event of [
			'motet:changing-account',
			'motet:stale-account',
			'motet:leaving-account',
			'pagehide'
		]) {
			window.addEventListener(event, clearAccount, { signal });
		}

		document.addEventListener(
			'visibilitychange',
			() => {
				if (document.hidden) {
					reset();
					notebook = '';
				}
			},
			{ signal }
		);

		return () => {
			controller.abort();
			pending?.abort();
		};
	});

	async function review(
		action?: (copies: LocalRecords, signal: AbortSignal) => void | Promise<void>
	) {
		if (busy) return;
		const account = did;
		const copies = records;
		pending = new AbortController();
		const { signal } = pending;
		busy = true;
		issue = '';
		status = '';
		let checked = false;

		try {
			const [active] = await browserAccounts(signal);

			if (signal.aborted) return;

			if (active?.did !== account || did !== account || (copies && copies.author !== account)) {
				records = undefined;
				issue = 'Your account changed. Reload Settings to continue.';

				return;
			}

			checked = true;

			if (action && copies) await action(copies, signal);

			if (!signal.aborted) records = localRecords(account);
		} catch (error) {
			if (signal.aborted) return;
			records = undefined;

			if (!checked) issue = 'Could not verify your account. Check your connection and sign-in.';
			else if (error instanceof DraftConflict)
				issue = 'The saved copy changed. Review it again before deleting.';
			else issue = 'Could not finish. Check browser storage and try again.';
		} finally {
			if (!signal.aborted) busy = false;
		}
	}

	function download(copies: LocalRecords) {
		const file = new Blob([exportRecords(copies)], { type: 'application/json' });
		const url = URL.createObjectURL(file);
		const link = document.createElement('a');
		link.href = url;
		link.download = 'motet-public-drafts-and-places.json';
		window.setTimeout(() => URL.revokeObjectURL(url), 60_000);
		link.click();
	}

	function discard({ destination, saved }: LocalRecords['drafts'][number]) {
		if (
			!confirm(
				`Permanently delete the saved draft for ${destination.scene} in ${destination.world} from this browser?`
			)
		)
			return;
		void review(async (_, signal) => {
			await changeDraft(destination, saved, null, signal);

			if (!signal.aborted) status = 'Saved draft deleted.';
		});
	}

	function clear() {
		if (
			!confirm(
				'Clear this account’s saved reading places from this browser? This cannot be undone.'
			)
		)
			return;
		void review(({ author, places }) => {
			if (clearPlaces(author, places)) status = 'Saved places cleared.';
			else issue = 'Your saved places changed. Review the list again before clearing it.';
		});
	}
</script>

{#snippet sceneLink(world: string, scene: string, place?: Place)}
	<a
		href={resolve(
			place
				? `/w/[world]/play/[scene]?from=${place.epoch}:${place.seq}`
				: '/w/[world]/play/[scene]',
			{
				world: encodeURIComponent(world),
				scene: encodeURIComponent(scene)
			}
		)}
	>
		<bdi>{scene}</bdi> · <bdi>{world}</bdi>
	</a>
{/snippet}

{#key `${did}:${generation}`}
	<PublicRecords {did} {onremoving} />
	<div class="copies recovery">
		<strong>Personal notes</strong>
		<p>Enter a World ID to copy or delete your own notes, even after leaving that World.</p>
		<label class="m-field__root">
			<span class="m-field__label">World ID</span>
			<input
				class="m-field__control"
				placeholder="did:…"
				type="text"
				autocomplete="off"
				autocorrect="off"
				spellcheck="false"
				maxlength="2048"
				bind:value={notebook}
			/>
		</label>
		{#if notebook.trim().startsWith('did:')}
			<PlayerNotes actor={did} world={notebook.trim()} recovery />
		{/if}
	</div>
{/key}

<div class="copies" aria-busy={busy}>
	<div class="row">
		<div>
			<strong>Saved in this browser</strong>
			<p>
				Public scene drafts and places for this account stay on this device after sign-out. They
				aren’t encrypted.
			</p>
		</div>
		<button
			class="m-button m-button--variant_outline"
			type="button"
			disabled={busy}
			onclick={() => review()}
		>
			{busy ? 'Checking…' : records ? 'Refresh' : 'View records'}
		</button>
	</div>
	{#if issue}<p role="alert">{issue}</p>{/if}
	<p role="status">{status}</p>
	{#if records && records.author === did}
		{#if records.unreadable}<p role="alert">
				Some drafts could not be read. They’re excluded from this list and export.
			</p>{/if}
		{#if records.drafts.length || records.places.length}
			<div class="row">
				<div>
					<strong>Export these copies</strong>
					<p>
						Download the drafts and places listed below as plain text in a JSON file. Keep the file
						private.
					</p>
				</div>
				<button
					class="m-button m-button--variant_tonal"
					type="button"
					disabled={busy}
					onclick={() => review(download)}
				>
					<span class="m-icon" aria-hidden="true">download</span>Export JSON
				</button>
			</div>
			{#if records.drafts.length}
				<h3>Public scene drafts ({records.drafts.length})</h3>
				{#each records.drafts as item (draftKey(item.destination))}
					<div class="row">
						<div>{@render sceneLink(item.destination.world, item.destination.scene)}</div>
						<button
							class="m-button m-button--variant_outline m-button--tone_danger m-button--size_sm"
							type="button"
							disabled={busy}
							onclick={() => discard(item)}>Delete saved draft</button
						>
					</div>
				{/each}
			{/if}
			{#if records.places.length}
				<h3>Saved places ({records.places.length})</h3>
				{#each records.places as place (place)}
					<div class="row">
						<div>{@render sceneLink(place.world, place.scene, place)}</div>
						<span>Place {place.seq + 1}</span>
					</div>
				{/each}
				<button
					class="m-button m-button--variant_outline m-button--tone_danger m-button--size_sm"
					type="button"
					disabled={busy}
					onclick={clear}>Clear saved places</button
				>
			{/if}
		{:else if !records.unreadable}
			<p>No drafts or places saved for this account.</p>
		{/if}
	{/if}
</div>

<style>
	.copies {
		max-width: 640px;
		overflow-wrap: anywhere;
	}
	.recovery {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 8px;
		margin-block: 24px;
	}
	.row {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 12px 20px;
		padding-block: 16px;
		border-bottom: 1px solid var(--line);
	}
	.row:first-child {
		padding-top: 0;
	}
	.row > div {
		flex: 1 1 240px;
		min-width: 0;
	}
	p {
		margin: 4px 0 0;
		font: var(--text-ui-meta);
		color: var(--ink-muted);
	}
	p[role='alert'] {
		color: var(--danger-ink);
	}
	h3 {
		margin: 24px 0 0;
		font: var(--text-ui-title);
	}
	.copies > button {
		margin-top: 16px;
	}
</style>
