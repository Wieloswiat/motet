<script lang="ts">
	import { flushSync, onMount, tick, untrack } from 'svelte';
	import { XrpcError } from '#lib/api.js';
	import { subscribeAccounts } from '#lib/components/accounts.js';
	import RenewSession from '#lib/components/RenewSession.svelte';
	import { guardProse } from '#lib/member-play/leave.js';
	import {
		campaign,
		writable,
		type Audience,
		type Book,
		type Change,
		type Content,
		type Entry
	} from './api.js';
	import { begin, type Draft } from './draft.js';
	import Editor from './Editor.svelte';
	import Index from './Index.svelte';
	import Reading from './Reading.svelte';
	import type { Period } from './schedule.js';

	let {
		actor,
		world,
		membersOnly,
		onDenied
	}: {
		actor: string;
		world: string;
		membersOnly: boolean;
		onDenied?: () => void;
	} = $props();

	const scope = untrack(() => ({ actor, world, membersOnly }));

	const sameScope = $derived(
		actor === scope.actor && world === scope.world && membersOnly === scope.membersOnly
	);

	let audience = $state<Audience>('members');
	let book = $state.raw<Book>();
	let request = $state.raw<AbortController>();
	let paused = $state(false);
	let stale = $state(false);
	let renew = $state(false);
	let issue = $state('');
	let notice = $state('');
	let section = $state('Timeline');
	let search = $state('');
	let period = $state<Period>();
	let trail = $state<string[]>([]);
	let draft = $state<Draft>();
	let retry = $state.raw<{ input: Change; kind: string; author: string }>();

	const mayRetry = $derived(
		retry &&
			book &&
			!book.archived &&
			(retry.input.action === 'rsvp' ||
				writable(book, retry.kind, retry.author, retry.input.action === 'delete'))
	);

	let conflict = $state(false);
	let reader = $state<HTMLElement>();
	const selected = $derived(book?.entries.find(({ id }) => id === trail.at(-1)));
	const dirty = $derived(!!draft && JSON.stringify([draft.value, draft.time]) !== draft.original);
	const confirmLeave = guardProse(() => dirty || !!retry);

	export function isBusy() {
		return !!request && !!retry;
	}

	export function canLeave() {
		return !isBusy() && confirmLeave();
	}

	function discard() {
		draft = undefined;
		retry = undefined;
		conflict = false;
	}

	function conceal() {
		request?.abort();
		request = undefined;
		book = undefined;
		search = '';
		period = undefined;
		trail = [];
		issue = '';
		notice = '';
		renew = false;
	}

	// A portal pause outlasts tab visibility. Only the portal may resume it.
	export function pause() {
		paused = true;
		conceal();
	}

	export function resume() {
		paused = false;

		if (audience === 'members' && !book) read();
	}

	function leave() {
		conceal();
		discard();
		stale = true;
	}

	$effect(() => {
		if (!sameScope) leave();
	});

	onMount(() => {
		const events = new AbortController();
		const { signal } = events;
		const lock = () => flushSync(leave);
		window.addEventListener('motet:leaving-account', lock, { signal });
		window.addEventListener('motet:changing-account', () => flushSync(conceal), { signal });
		window.addEventListener('motet:stale-account', () => flushSync(membersOnly ? pause : conceal), {
			signal
		});

		const unsubscribe = subscribeAccounts(([current]) => {
			if (current?.did !== actor) lock();
		});

		read();

		return () => {
			request?.abort();
			events.abort();
			unsubscribe();
		};
	});

	function open(id?: string) {
		if (id) trail = [...trail.slice(-11), id];
		else trail.pop();
		notice = '';
		void tick().then(() => reader?.focus());
	}

	function read(next = audience) {
		if (request || paused || stale || document.hidden) return;

		if (next !== audience && (draft || retry)) return;
		conceal();
		audience = next;
		void send({ ...scope, audience, action: 'list' });
	}

	function edit(kind: string, entry?: Entry) {
		if (!book || !writable(book, kind, entry?.author) || request || retry) return;
		conflict = false;
		draft = begin(kind, entry);
		notice = '';
		void tick().then(() => reader?.focus());
	}

	function cancel() {
		if (!canLeave()) return;
		discard();
		read();
	}

	function save(content: Content) {
		if (!draft || conflict || retry || !dirty || !book || !writable(book, content.kind)) return;
		void send({
			...scope,
			audience,
			action: draft.id ? 'save' : 'create',
			id: draft.id,
			revision: draft.revision,
			content,
			op: crypto.randomUUID()
		});
	}

	function change(answer?: string) {
		if (!selected || !book || retry) return;
		const { id, revision, content, author } = selected;

		if (
			!answer &&
			(!writable(book, content.kind, author, true) ||
				!window.confirm(`Delete this ${content.kind}? This cannot be undone.`))
		)
			return;
		void send({
			...scope,
			audience,
			id,
			revision,
			action: answer ? 'rsvp' : 'delete',
			answer,
			op: crypto.randomUUID()
		});
	}

	async function send(input: Change) {
		if (request || paused || stale || !sameScope || document.hidden || input.audience !== audience)
			return;

		if (input.op && (!book || book.archived)) return;
		const replay = !!retry;
		request = new AbortController();
		const { signal } = request;
		issue = '';
		notice = '';

		// The World may commit even if hiding the tab aborts this request.
		if (input.op && !retry)
			retry = {
				input,
				kind: input.content?.kind ?? selected?.content.kind ?? '',
				author: selected?.author ?? actor
			};

		try {
			const result = await campaign(input, signal);

			if (signal.aborted || !sameScope || document.hidden) return;
			book = result;

			if (input.op) {
				discard();

				if (input.action !== 'rsvp') {
					search = '';
					period = undefined;
				}

				if (input.action === 'delete') trail = [];
				notice = input.action === 'delete' ? 'Entry deleted.' : 'Saved.';
			} else if (draft && !retry) {
				// A fresh list may unlock an editor but never rebase its old text.
				const previous = draft;
				const entry = result.entries.find(({ id }) => id === previous.id);

				if (
					entry?.revision !== draft.revision ||
					!writable(result, draft.value.kind, entry?.author)
				)
					conflict = true;
			}
		} catch (error) {
			if (signal.aborted || !sameScope) return;
			const fault = error instanceof XrpcError ? error : undefined;
			conceal();

			if (fault?.status === 401 || fault?.error === 'AuthRequired') {
				window.dispatchEvent(new Event('motet:stale-account'));
			} else if (fault?.status === 403 || fault?.status === 404) {
				discard();
				renew = fault.error === 'OAuthSessionRequired';
				issue =
					audience === 'gm'
						? 'Couldn’t confirm access to GM notes.'
						: 'Only current World members can open the campaign.';

				if (audience === 'members' && !renew) onDenied?.();
			} else if (
				input.op &&
				!replay &&
				(fault?.error === 'Conflict' || fault?.error === 'InvalidRequest')
			) {
				retry = undefined;
				conflict = fault.error === 'Conflict' && !!draft?.id;
				issue =
					fault.error === 'Conflict'
						? 'The campaign changed. Check the latest entries.'
						: 'Check the title, dates, text and links.';
			} else
				issue = retry
					? 'Couldn’t confirm the change. Check access before retrying.'
					: 'Couldn’t load the campaign.';
		} finally {
			if (!signal.aborted) request = undefined;
		}
	}
</script>

<svelte:document
	onvisibilitychange={() => {
		if (document.hidden) flushSync(conceal);
		else if (!paused) resume();
	}}
/>
<svelte:window
	onpagehide={() => flushSync(conceal)}
	onpageshow={() => {
		if (!paused) resume();
	}}
/>

{#if sameScope && !paused && !stale}
	<section aria-label="Campaign" tabindex="-1" bind:this={reader} aria-busy={!!request}>
		<header>
			<h1 data-member-heading tabindex="-1">Campaign</h1>
			{#if book}
				<span class="m-meta"
					><span class="m-icon" aria-hidden="true">lock</span>{audience === 'gm'
						? 'Owner and Lore editors only'
						: 'World members only'}</span
				>
			{/if}
			{#if !draft && !retry && !request}
				{#if audience === 'gm'}<button
						class="m-button m-button--variant_outline m-button--size_sm"
						type="button"
						onclick={() => read('members')}>Member entries</button
					>
				{:else if book?.lore}<button
						type="button"
						class="m-button m-button--variant_outline m-button--size_sm"
						onclick={() => read('gm')}>GM notes</button
					>{/if}
				{#if book}<button
						class="m-button m-button--variant_text m-button--size_sm"
						type="button"
						onclick={() => read()}>Refresh</button
					>{/if}
			{/if}
		</header>
		{#if issue}<p role="alert">{issue}</p>{/if}
		{#if notice}<p role="status">{notice}</p>{/if}
		{#if request}<p role="status">{retry ? 'Checking the campaign…' : 'Loading campaign…'}</p>
		{:else if !book}
			{#if renew}<RenewSession {actor} />{/if}
			<button class="m-button m-button--variant_outline" type="button" onclick={() => read()}
				>{audience === 'gm' ? 'Open GM notes' : 'Check campaign access'}</button
			>
		{:else}
			{#if book.archived}<p>Archived · Read only</p>{/if}
			{#if retry}
				{@const pending = retry.input}
				<p role="alert">
					This change may already be saved. {mayRetry
						? 'You can try the same change again.'
						: 'You no longer have permission to retry.'}
				</p>
				<div class="line">
					<button class="m-button m-button--variant_outline" type="button" onclick={cancel}
						>Discard retry and refresh</button
					>
					{#if mayRetry}<button
							class="m-button m-button--variant_filled"
							type="button"
							onclick={() => send(pending)}>Retry same change</button
						>{/if}
				</div>
			{:else if draft}
				{#if conflict}<p role="alert">
						This draft can’t replace the latest entry. Copy any text you want to keep before
						cancelling.
					</p>{/if}
				<Editor
					bind:draft
					entries={book.entries}
					locked={conflict || book.archived}
					{dirty}
					onsave={save}
					oncancel={cancel}
				/>
			{:else if selected}
				{@const entry = selected}
				<Reading
					{book}
					{entry}
					onopen={open}
					onback={() => open()}
					onedit={() => edit(entry.content.kind, entry)}
					ondelete={() => change()}
					onanswer={change}
				/>
			{:else}
				<Index {book} bind:section bind:search bind:period onopen={open} oncreate={edit} />
			{/if}
		{/if}
	</section>
{/if}

<style>
	section {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 18px;
		overflow-wrap: anywhere;
		scroll-margin-top: var(--chrome-offset, 72px);
	}
	section > button {
		justify-self: start;
	}
	header,
	.line {
		display: flex;
		align-items: center;
		gap: 8px;
		flex-wrap: wrap;
	}
	h1 {
		font: 600 28px/34px var(--font-ui);
		margin-inline-end: 6px;
	}
	.m-meta {
		white-space: normal;
		margin-inline-end: auto;
	}
</style>
