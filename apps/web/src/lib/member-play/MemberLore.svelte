<script lang="ts">
	import { flushSync, onMount, tick, untrack } from 'svelte';
	import { XrpcError } from '#lib/api.js';
	import RenewSession from '#lib/components/RenewSession.svelte';
	import PageTree from '#lib/lore/PageTree.svelte';
	import { byteLength } from '#lib/text.js';
	import { guardProse } from './leave.js';
	import {
		content,
		memberLore,
		pageLimit,
		type Change,
		type Content,
		type Entry,
		type Library
	} from './lore/api.js';
	import Editor from './lore/Editor.svelte';
	import History from './lore/History.svelte';
	import Reader from './lore/Reader.svelte';

	let {
		actor,
		world,
		archived,
		onDenied
	}: {
		actor: string;
		world: string;
		archived: boolean;
		onDenied?: () => void;
	} = $props();

	const scope = untrack(() => ({ actor, world }));
	const sameWorld = $derived(scope.actor === actor && scope.world === world);
	let requests = new AbortController();
	let library = $state.raw<Library>();
	const selected = $derived(library?.current?.page);
	let resumePage: string | undefined;
	let trail = $state<string[]>([]);
	let search = $state('');
	let q = $state('');

	let draft = $state<{
		value: Content;
		original: string;
		page?: string;
		revision?: string;
		keepVersion: boolean;
		retaining?: boolean;
	}>();

	let retry = $state.raw<Change>();
	let conflict = $state(false);
	let busy = $state(false);
	let paused = $state(false);
	let issue = $state('');
	let notice = $state('');
	let renew = $state(false);
	let reading = $state<HTMLElement>();
	let navigation = $state<HTMLElement>();

	const writable = $derived(
		sameWorld && !archived && library?.canEdit === true && !library.archived
	);

	const dirty = $derived(!!draft && JSON.stringify(draft.value) !== draft.original);
	const confirmLeave = guardProse(() => dirty || !!retry);

	export function canLeave(): boolean {
		return !busy && confirmLeave();
	}

	export function isBusy(): boolean {
		return busy;
	}

	onMount(() => {
		checkAccess();

		return () => requests.abort();
	});

	$effect(() => {
		if (!sameWorld) conceal();
	});

	function focusPage() {
		void tick().then(() => reading?.focus());
	}

	// Keep the draft and any uncertain write only in this tab. Even the editor
	// must wait for a fresh Lore read before showing the author's work again.
	function conceal(page?: string) {
		resumePage = page;
		requests.abort();
		requests = new AbortController();
		library = undefined;
		trail = [];
		busy = false;
		issue = '';
		notice = '';
		search = '';
		q = '';
	}

	// A tab becoming visible does not confirm the writer. Wait for the portal
	// to recheck the account and World before requesting Lore again.
	export function suspend(): boolean {
		if (!paused) conceal();
		paused = true;

		return !!draft || !!retry;
	}

	export function resume() {
		paused = false;
		checkAccess();
	}

	function checkAccess() {
		if (!paused && !library && !busy && !document.hidden) read(resumePage);
	}

	function read(page?: string, query = '', direction?: 'back') {
		if (byteLength(query) > 240) {
			issue = 'Shorten your search to 240 bytes or fewer.';

			return;
		}

		void send({ ...scope, action: page ? 'get' : 'list', page, q: query || undefined }, direction);
	}

	function open(page?: string, direction?: 'back') {
		if (!draft && !retry) read(page, q, direction);
	}

	// Only the latest authorized index can tell us which stops still exist.
	function visit({ current, pages }: Library, back: boolean) {
		if (!current || draft || retry) {
			trail = [];

			return;
		}

		if (back) trail.pop();
		else if (selected && selected !== current.page) trail.push(selected);

		trail = trail.filter((id) => pages.some((page) => page.page === id)).slice(-12);

		while (trail.at(-1) === current.page) trail.pop();
	}

	function reset() {
		draft = undefined;
		retry = undefined;
		conflict = false;
	}

	function cancel() {
		if (!canLeave()) return;
		reset();
		conceal();
		read();
	}

	function edit(entry?: Entry, parent?: string) {
		if (!writable || busy || retry) return;
		const value = entry ? content(entry) : { title: '', body: '', links: [], info: [], parent };
		draft = {
			value,
			original: JSON.stringify(value),
			keepVersion: false,
			retaining: entry?.keepVersion,
			page: entry?.page,
			revision: entry?.revision
		};
		issue = '';
		notice = '';
		focusPage();
	}

	function save() {
		if (!draft || !dirty || conflict || retry) return;
		const input = content(draft.value);
		input.title = input.title.trim();

		for (const fact of input.info) {
			fact.label = fact.label.trim();
			fact.value = fact.value.trim();
		}

		void send({
			...scope,
			action: draft.page ? 'save' : 'create',
			page: draft.page,
			revision: draft.revision,
			op: crypto.randomUUID(),
			keepVersion: draft.keepVersion || undefined,
			content: input
		});
	}

	function historyOf(entry: Entry, before?: string) {
		void send({ ...scope, action: 'history', page: entry.page, revision: entry.revision, before });
	}

	function restore(source: Entry, keepVersion: boolean) {
		const current = library?.current;

		if (!current || library?.previous !== source || source.page !== current.page) return;

		void send({
			...scope,
			action: 'restore',
			page: current.page,
			revision: current.revision,
			source: source.revision,
			op: crypto.randomUUID(),
			keepVersion: keepVersion || undefined,
			content: content(source)
		});
	}

	function remove(entry: Entry) {
		const dependent = library?.pages.find(
			(item) => item.parent === entry.page || item.links.includes(entry.page)
		);

		if (dependent) {
			issue =
				dependent.parent === entry.page
					? `Move “${dependent.title}” to a different parent first.`
					: `Remove the link from “${dependent.title}” first.`;

			return;
		}

		if (
			!window.confirm(
				'Current members can read shared previous versions. Delete this page and its entire history from Lore? This cannot be undone. Copies and backups may remain.'
			)
		)
			return;
		void send({
			...scope,
			action: 'delete',
			page: entry.page,
			revision: entry.revision,
			op: crypto.randomUUID()
		});
	}

	async function send(input: Change, direction?: 'back') {
		const { signal } = requests;
		const writing = !!input.op;
		const resending = !!retry;

		if (busy || signal.aborted || document.hidden || !sameWorld || (writing && !writable)) return;

		// The World can commit before a tab switch aborts the response.
		if (writing) retry = input;
		busy = true;
		issue = '';
		notice = '';
		renew = false;

		try {
			const result = await memberLore(input, signal);

			if (signal.aborted || !sameWorld) return;

			if (!result) {
				conceal();
				issue = 'Couldn’t confirm Lore access.';

				return;
			}

			visit(result, direction === 'back');
			library = result;
			q = input.q ?? '';
			search = q;

			if (writing) {
				reset();
				notice =
					input.action === 'delete'
						? 'Page deleted.'
						: input.action === 'restore'
							? 'Version restored as a new edit.'
							: 'Page saved.';
			} else if (draft && !retry) {
				const target = draft.page;
				conflict = target
					? result.pages.find((item) => item.page === target)?.revision !== draft.revision
					: result.pages.length >= pageLimit;
			}

			if (result.current || writing) focusPage();
			else if (direction === 'back') void tick().then(() => navigation?.focus());
		} catch (error) {
			if (signal.aborted || !sameWorld) return;
			const code = error instanceof XrpcError ? error.error : '';

			if (error instanceof XrpcError && (error.status === 401 || code === 'AuthRequired')) {
				flushSync(suspend);
				window.dispatchEvent(new Event('motet:stale-account'));

				return;
			}

			if (
				(error instanceof XrpcError && error.status === 403) ||
				['Forbidden', 'OAuthSessionRequired', 'NotFound'].includes(code)
			) {
				conceal();
				renew = code === 'OAuthSessionRequired';
				issue = 'Lore access could not be confirmed.';

				if (!renew && code !== 'NotFound') onDenied?.();
			} else if (!writing) {
				conceal();
				issue =
					code === 'Conflict' && input.action === 'history'
						? 'The page changed. Reopen it before checking its history.'
						: 'Couldn’t load Lore.';
			} else if (code === 'Conflict' || (!resending && code === 'InvalidRequest')) {
				// Someone may have edited a page after the first create committed.
				// A conflict on replay doesn't authorize a duplicate.
				if (resending && input.action === 'create') return;

				retry = undefined;
				conflict = code === 'Conflict';

				if (!conflict) issue = 'Check the title, text, facts and linked pages.';
			}
		} finally {
			if (!signal.aborted) busy = false;
		}
	}
</script>

<svelte:document
	onvisibilitychange={() => {
		if (document.hidden) {
			// Retain only the page ID for an ordinary tab switch, never an editor or search.
			flushSync(() => conceal(draft || retry ? undefined : selected));
		} else checkAccess();
	}}
/>
<svelte:window onpagehide={() => flushSync(conceal)} onpageshow={checkAccess} />

{#if sameWorld && !paused}
	<section class="library" aria-label="Lore" aria-busy={busy}>
		{#if library && !draft && !retry && !conflict}
			{@const count = library.pages.filter((item) => item.matches).length}
			<nav aria-label="Lore pages" tabindex="-1" bind:this={navigation}>
				<form
					role="search"
					method="post"
					autocomplete="off"
					onsubmit={(event) => {
						event.preventDefault();
						read(undefined, search.trim());
					}}
				>
					<div class="m-input__root">
						<button
							class="m-input__addon"
							data-side="start"
							type="submit"
							disabled={busy}
							aria-label="Search lore"><span class="m-icon" aria-hidden="true">search</span></button
						>
						<input
							class="m-input__control"
							type="search"
							aria-label="Search lore"
							placeholder="Search lore"
							bind:value={search}
							maxlength="240"
							spellcheck="false"
							disabled={busy}
						/>
					</div>
				</form>
				{#if q}
					<div class="line">
						<span class="m-meta">{count} {count === 1 ? 'match' : 'matches'}</span>
						<button
							type="button"
							class="m-button m-button--variant_text m-button--size_sm"
							disabled={busy}
							onclick={() => read()}>Clear</button
						>
					</div>
				{/if}
				{#key q}
					<PageTree pages={library.pages} {q} active={selected} onselect={open} />
				{/key}
				{#if writable && library.pages.length < pageLimit}
					<button
						class="m-button m-button--variant_outline m-button--size_sm"
						type="button"
						disabled={busy}
						onclick={() => edit()}
						><span class="m-icon" aria-hidden="true">add</span>New page</button
					>
				{/if}
			</nav>
		{/if}
		<section class="reading" aria-label="Lore reader" tabindex="-1" bind:this={reading}>
			{#if busy}<p role="status">{retry ? 'Saving…' : 'Loading Lore…'}</p>
			{:else if notice}<p role="status">{notice}</p>{/if}
			{#if issue}<p role="alert">{issue}</p>{/if}
			{#if !library}
				{#if !busy}
					<button type="button" class="m-button m-button--variant_outline" onclick={checkAccess}
						>Check Lore access</button
					>
					{#if renew}<RenewSession {actor} />{/if}
				{/if}
			{:else}
				{@const { pages, current } = library}
				{#if retry && !busy}
					{@const request = retry}
					<p role="alert">This change may already be saved.</p>
					<div class="line">
						{#if writable}<button
								type="button"
								class="m-button m-button--variant_filled"
								onclick={() => send(request)}>Retry same change</button
							>{/if}
						{#if !draft}<button
								type="button"
								class="m-button m-button--variant_text"
								onclick={cancel}>Back to Lore</button
							>{/if}
					</div>
				{:else if conflict}
					<p role="alert">
						{#if draft && !draft.page && pages.length >= pageLimit}
							Lore is full. Make room before adding another page.
						{:else}The page or its links changed.{/if}{draft ? ' Your draft is still here.' : ''}
					</p>
					{#if draft && !draft.page}
						<button
							type="button"
							class="m-button m-button--variant_outline"
							disabled={busy}
							onclick={() => read()}>Refresh pages</button
						>
					{:else if draft?.page && (!current || current.revision === draft.revision) && pages.some((item) => item.page === draft?.page)}
						<button
							type="button"
							class="m-button m-button--variant_outline"
							disabled={busy}
							onclick={() => read(draft?.page)}>Compare latest page</button
						>
					{:else if !draft}
						<button
							type="button"
							class="m-button m-button--variant_outline"
							disabled={busy}
							onclick={cancel}>Reload Lore</button
						>
					{/if}
				{/if}
				{#if draft}
					{#if !writable}<p>
							This World is read-only. Keep a copy of your draft before leaving.
						</p>{/if}
					<Editor
						bind:draft={draft.value}
						bind:keepVersion={draft.keepVersion}
						retaining={draft.retaining}
						page={draft.page}
						{pages}
						canSave={dirty && !conflict}
						locked={busy || !!retry || !writable}
						onsave={save}
						oncancel={cancel}
					/>
					{#if conflict && draft.page && current && current.revision !== draft.revision}
						<h3>Latest page</h3>
						<Reader page={current} {pages} />
					{/if}
				{:else if current && !conflict && !retry && library.more !== undefined}
					{#if !busy}
						<History
							{current}
							{pages}
							{writable}
							previous={library.previous}
							more={library.more}
							onback={() => open(current.page)}
							onolder={(before) => historyOf(current, before)}
							onrestore={restore}
						/>
					{/if}
				{:else if current && !conflict && !retry}
					<div class="line">
						{#if trail.length}
							<button
								type="button"
								class="m-button m-button--variant_text m-button--size_sm"
								disabled={busy}
								onclick={() => open(trail.at(-1), 'back')}
								><span class="m-icon" aria-hidden="true">arrow_back</span>Back to last page</button
							>
						{/if}
						<button
							type="button"
							class="m-button m-button--variant_text m-button--size_sm"
							disabled={busy}
							onclick={() => open(undefined, 'back')}
							><span class="m-icon" aria-hidden="true">menu_book</span>{q
								? 'Back to results'
								: 'Back to pages'}</button
						>
					</div>
					<Reader page={current} {current} {pages} onselect={open}>
						{#snippet actions()}
							<button
								type="button"
								class="m-button m-button--variant_text m-button--size_sm"
								disabled={busy}
								onclick={() => historyOf(current)}>Version history</button
							>
							{#if writable}
								{#if pages.length < pageLimit}
									<button
										type="button"
										class="m-button m-button--variant_text m-button--size_sm"
										disabled={busy}
										onclick={() => edit(undefined, current.page)}>New subpage</button
									>
								{/if}
								<button
									type="button"
									class="m-button m-button--variant_outline m-button--size_sm"
									disabled={busy}
									onclick={() => edit(current)}
									><span class="m-icon" aria-hidden="true">edit</span>Edit page</button
								>
								<button
									type="button"
									class="m-button m-button--variant_text m-button--tone_danger m-button--size_sm"
									disabled={busy}
									onclick={() => remove(current)}>Delete page</button
								>
							{/if}
						{/snippet}
					</Reader>
				{:else if !retry && !conflict}
					<h2 class="m-flanked">Lore</h2>
					<p>
						{!pages.length
							? 'No lore pages yet.'
							: q && !pages.some((item) => item.matches)
								? 'No matching pages.'
								: 'Choose a page to read.'}
					</p>
				{/if}
			{/if}
		</section>
	</section>
{/if}

<style>
	.library {
		display: flex;
		flex-wrap: wrap;
		gap: 28px;
		align-items: flex-start;
		overflow-wrap: anywhere;
	}
	nav {
		scroll-margin-top: calc(var(--chrome-offset, 72px) + 10px);
		flex: 1 1 200px;
		min-width: 0;
		max-width: 100%;
		display: flex;
		flex-direction: column;
		gap: 12px;
	}
	button {
		cursor: pointer;
		pointer-events: auto;
	}
	.line {
		display: flex;
		align-items: center;
		gap: 8px;
		flex-wrap: wrap;
		justify-content: space-between;
	}
	.reading {
		flex: 999 1 480px;
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 14px;
		min-width: 0;
		scroll-margin-top: calc(var(--chrome-offset, 72px) + 10px);
	}
	.reading > button {
		justify-self: start;
	}
	[role='alert'] {
		color: var(--danger-ink);
	}
	h2 {
		margin: 0;
		font: var(--display-weight) calc(32px * var(--display-adjust, 1))/1.2 var(--font-display);
	}
	@media (min-width: 1050px) {
		nav {
			position: sticky;
			top: calc(var(--chrome-offset, 72px) + 8px);
		}
	}
	@media (max-width: 740px) {
		nav {
			flex-basis: 100%;
		}
	}
</style>
