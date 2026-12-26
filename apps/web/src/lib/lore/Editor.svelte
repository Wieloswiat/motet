<script lang="ts">
	import { resolve } from '$app/paths';
	import {
		at_motet_pilot_editlore as api,
		type at_motet_pilot_loredefs as lore
	} from '@motet/lexicons';
	import { onDestroy, tick, untrack } from 'svelte';
	import { procedure, XrpcError } from '#lib/api.js';
	import { references } from '#lib/links/inline.js';
	import { guardProse } from '#lib/member-play/leave.js';
	import { localPreferences } from '#lib/motet/local-preferences.svelte.js';
	import { byteLength } from '#lib/text.js';
	import Article from './Article.svelte';
	import FormatBar from './FormatBar.svelte';
	import FormatPages from './FormatPages.svelte';
	import { article, visibleText } from './article.js';
	import { ancestors, qualifiedTitle } from './pages.js';

	let {
		world,
		actor,
		pages,
		entry,
		parent,
		mode: action,
		onsaved,
		oncancel
	}: {
		world: string;
		actor: string;
		pages: lore.Summary[];
		entry?: lore.Entry;
		parent?: string;
		onsaved?: () => void;
		mode: 'create' | 'save' | 'suggest' | 'restore';
		oncancel: () => void;
	} = $props();

	const index = $derived(new Map(pages.map((page) => [page.page, page])));
	const titles = $derived(new Map(pages.map((page) => [page.page, qualifiedTitle(page, index)])));
	const prefs = localPreferences();
	const controller = new AbortController();

	onDestroy(() => controller.abort());

	// Pin the revision at the start of editing, even if a newer one reaches the surrounding page.
	const original = untrack(() => entry);
	const mode = untrack(() => action);
	const owner = untrack(() => ({ actor, world }));

	const revision = untrack(() =>
		mode === 'restore' && original ? index.get(original.page)?.cid : original?.cid
	);

	const parents = $derived(
		pages
			.filter(
				(p) =>
					!original ||
					(p.page !== original.page && !ancestors(p, index).some((a) => a.page === original.page))
			)
			.map((page) => page.page)
	);

	function* mentions(body: string) {
		for (const chunk of visibleText(body)) {
			for (const target of references(chunk)) {
				if (
					target.kind === 'lore' &&
					target.world === owner.world &&
					target.page &&
					target.page !== original?.page &&
					!target.version
				)
					yield target.page;
			}
		}
	}

	// The record has one set of related pages. Keep the manually chosen ones
	// separate so moving the last mention into a spoiler also removes its backlink.
	const initialMentions = new Set(mentions(original?.body ?? ''));

	let draft = $state<lore.Content>({
		title: original?.title ?? '',
		parent: original ? original.parent : untrack(() => parent),
		body: original?.body ?? '',
		info: original?.info.map(({ label, value }) => ({ label, value })) ?? [],
		links: original?.links.filter((id) => !initialMentions.has(id)) ?? []
	});

	const inline = $derived(new Set(mentions(draft.body)));
	const links = $derived([...new Set([...draft.links, ...inline])]);

	const choices = $derived(
		pages
			.filter((page) => page.page !== original?.page && !links.includes(page.page))
			.map((page) => page.page)
	);

	const start = JSON.stringify(untrack(() => draft));
	let busy = $state(false);
	let retry = $state.raw<api.EditLoreInput>();
	let saved = $state.raw<api.EditLoreOutput>();
	let preview = $state(false);
	let previewArea = $state<HTMLElement>();
	let formatBar = $state<FormatBar>();
	let selection = $state<{ start: number; end: number }>();
	let issue = $state('');
	let conflict = $state(false);
	let copied = $state('');
	let manual = $state<{ draft: string; text: string }>();
	const serialized = $derived(JSON.stringify(draft));
	const dirty = $derived(serialized !== start);

	const ownsDraft = $derived(owner.actor === actor && owner.world === world);
	const locked = $derived(busy || !!retry || !!saved || !ownsDraft);
	const params = { world: encodeURIComponent(owner.world) };

	const latest = original
		? resolve(`/w/[world]/lore?page=${encodeURIComponent(original.page)}#article`, params)
		: resolve('/w/[world]/lore', params);

	async function togglePreview() {
		preview = !preview;
		await tick();

		if (preview) previewArea?.focus();
		else formatBar?.focus();
	}

	// Copying a proposal finishes it. A rescued draft is still unpublished.
	const confirmLeave = guardProse(
		() => !saved && (!!retry || busy || (dirty && (mode !== 'suggest' || serialized !== copied)))
	);

	function problem() {
		if (!draft.title.trim() || byteLength(draft.title.trim()) > 360)
			return 'Enter a title up to 360 bytes.';

		if (byteLength(draft.body) > 16384) return 'Shorten the text to 16,384 bytes or fewer.';

		if (
			draft.info.some(
				(f) =>
					!f.label.trim() ||
					!f.value.trim() ||
					byteLength(f.label.trim()) > 120 ||
					byteLength(f.value.trim()) > 360
			)
		)
			return 'Complete each fact. Use up to 120 bytes for its name and 360 for its value.';

		if (draft.parent && !parents.includes(draft.parent)) return 'Choose a different parent page.';

		if (links.length > 16) return 'Choose up to 16 related pages, including links in the text.';

		if (links.some((id) => !index.has(id) || id === original?.page))
			return 'Remove links to unavailable pages.';

		return '';
	}

	async function copy() {
		if (busy || !ownsDraft) return;
		const snapshot = serialized;
		const label = mode === 'suggest' ? 'Suggested edit' : 'Draft';
		const lines = [`${label}: ${location.origin}${latest}`, draft.title];

		if (draft.parent) lines.push(`Parent: ${titles.get(draft.parent) ?? draft.parent}`);

		for (const fact of draft.info) lines.push(`${fact.label}: ${fact.value}`);

		for (const id of links) lines.push(`Related: ${titles.get(id) ?? id}`);
		lines.push('', draft.body);
		const text = lines.join('\n');
		manual = undefined;
		copied = '';
		busy = true;

		try {
			await navigator.clipboard.writeText(text);
			copied = snapshot;
		} catch {
			manual = { draft: snapshot, text };
		} finally {
			busy = false;
		}
	}

	function publish() {
		if (locked || selection) return;
		preview = false;
		issue = problem();

		if (issue) return;

		if (mode === 'suggest') return void copy();

		if (mode !== 'create' && (!original || !revision)) return;
		void send({
			world,
			actor,
			op: crypto.randomUUID(),
			action: mode === 'create' ? 'create' : 'save',
			page: original?.page,
			swapRecord: revision,
			content: {
				body: draft.body,
				links,
				info: draft.info.map(({ label, value }) => ({ label: label.trim(), value: value.trim() })),
				title: draft.title.trim(),
				parent: draft.parent || undefined
			}
		});
	}

	function remove() {
		if (locked || selection || mode !== 'save' || !original || !revision || dirty) return;

		const dependent = pages.find(
			(page) => page.parent === original.page || page.links.includes(original.page)
		);

		if (dependent) {
			issue =
				dependent.parent === original.page
					? `Move “${dependent.title}” to a different parent first.`
					: `Remove the link from “${dependent.title}” first.`;

			return;
		}

		if (
			!window.confirm(`Delete “${original.title}” and its history from Lore? This can’t be undone.`)
		)
			return;
		void send({
			actor,
			world,
			op: crypto.randomUUID(),
			action: 'delete',
			page: original.page,
			swapRecord: revision
		});
	}

	async function send(input: api.EditLoreInput) {
		const { signal } = controller;

		if (busy || signal.aborted || saved || input.actor !== actor || input.world !== world) return;
		busy = true;
		issue = '';
		conflict = false;

		try {
			const result = await procedure<api.EditLoreInput, api.EditLoreOutput>(
				api.EditLoreNsid,
				input,
				AbortSignal.any([signal, AbortSignal.timeout(45000)]),
				input.actor
			);

			if (signal.aborted) return;

			if (
				!result.canEdit ||
				!result.page ||
				(input.page && input.page !== result.page) ||
				(input.action !== 'delete' && !result.cid)
			)
				throw new Error('Unconfirmed change');
			saved = result;
			onsaved?.();
		} catch (error) {
			if (signal.aborted) return;
			const code = error instanceof XrpcError ? error.error : '';

			if (code === 'Forbidden' || code === 'AuthRequired' || code === 'OAuthSessionRequired')
				issue = 'Check your account and World permissions before trying again.';
			else if (code === 'Conflict' || code === 'NotFound') {
				conflict = true;
				issue = retry
					? 'Your first attempt may have succeeded. Check Lore before trying again.'
					: 'The page or its links changed. Copy your draft and compare it with the latest page.';
			} else if (code === 'InvalidRequest')
				issue = 'Check the title, text, facts and linked pages.';
			else {
				issue = 'Couldn’t confirm the change. Retry this same request.';
				retry = input;
			}
		} finally {
			busy = false;
		}
	}
</script>

{#if saved}
	<p role="status">
		{saved.cid ? 'Page published.' : 'Page deleted.'} Lore may take a moment to update.
	</p>
	<a
		data-sveltekit-reload
		href={saved.cid && saved.page
			? resolve(`/w/[world]/lore?page=${encodeURIComponent(saved.page)}`, {
					world: encodeURIComponent(world)
				})
			: resolve('/w/[world]/lore', { world: encodeURIComponent(world) })}
		>{saved.cid ? 'Open page' : 'Back to lore'}</a
	>
{:else}
	<div class="editor">
		<div class="line">
			<h1>
				{mode === 'create'
					? 'New lore page'
					: mode === 'suggest'
						? 'Suggest an edit'
						: mode === 'restore'
							? 'Restore revision'
							: 'Edit page'}
			</h1>
			<button
				type="button"
				class="m-button m-button--variant_outline m-button--size_sm"
				disabled={locked || !!selection}
				aria-expanded={preview}
				onclick={togglePreview}
			>
				<span class="m-icon" aria-hidden="true">{preview ? 'edit' : 'visibility'}</span>
				{preview ? 'Back to editing' : 'Preview'}
			</button>
		</div>
		{#if mode === 'restore' && original}<p>From {prefs.dateLabel(original.updatedAt)}</p>{/if}
		{#if preview}
			<section aria-label="Page preview" tabindex="-1" bind:this={previewArea}>
				<h2 dir="auto">{draft.title.trim()}</h2>
				{#if draft.info.length}
					<dl class="m-datalist__root m-datalist__root--variant_stacked">
						{#each draft.info as fact, i (i)}
							<div class="m-datalist__item m-datalist__item--variant_stacked">
								<dt class="m-datalist__label m-datalist__label--variant_stacked" dir="auto">
									{fact.label.trim()}
								</dt>
								<dd class="m-datalist__value m-datalist__value--variant_stacked" dir="auto">
									{fact.value.trim()}
								</dd>
							</div>
						{/each}
					</dl>
				{/if}
				{#if draft.body.trim()}<Article blocks={article(draft.body)} />{:else}<p>
						Nobody has written this page yet.
					</p>{/if}
			</section>
		{/if}
		<fieldset hidden={preview} disabled={locked} oninput={() => (issue = '')}>
			<label class="m-field__root"
				><span class="m-field__label">Title</span><span class="m-input__root"
					><input
						class="m-input__control"
						maxlength="360"
						required
						bind:value={draft.title}
					/></span
				></label
			>
			{#if parents.length || draft.parent}
				<FormatPages
					label="Parent page"
					empty="Top level"
					choices={parents}
					{titles}
					selected={draft.parent}
					onpick={(id) => (draft.parent = id || undefined)}
				/>
			{/if}
			<FormatBar
				{world}
				{pages}
				excludePage={original?.page}
				bind:this={formatBar}
				bind:selection
				bind:body={draft.body}
				disabled={locked}
				onchange={() => (issue = '')}
			/>
			{#each draft.info as fact, i (i)}
				<div class="fact">
					<span class="m-input__root"
						><input
							class="m-input__control"
							aria-label={`Fact ${i + 1} name`}
							placeholder="Name"
							maxlength="120"
							bind:value={fact.label}
						/></span
					>
					<span class="m-input__root"
						><input
							class="m-input__control"
							aria-label={`Fact ${i + 1} value`}
							placeholder="Value"
							maxlength="360"
							bind:value={fact.value}
						/></span
					>
					<button
						type="button"
						class="m-icon-button"
						aria-label={`Remove fact ${i + 1}`}
						title="Remove fact"
						onclick={() => draft.info.splice(i, 1)}
						><span class="m-icon" aria-hidden="true">close</span></button
					>
				</div>
			{/each}
			{#if draft.info.length < 8}<button
					class="m-button m-button--variant_outline m-button--size_sm"
					type="button"
					onclick={() => draft.info.push({ label: '', value: '' })}>Add fact</button
				>{/if}
			{#if choices.length && links.length < 16}
				<FormatPages
					label="Related pages"
					empty="Add link"
					{choices}
					{titles}
					onpick={(id) => {
						if (id && !links.includes(id)) draft.links.push(id);
					}}
				/>
			{/if}
		</fieldset>
		{#if links.length}
			<div class="line">
				<span class="m-meta">{links.length} / 16 related</span>
				{#each links as id (id)}
					{@const title = titles.get(id) ?? 'Unavailable'}
					{#if preview || !draft.links.includes(id)}
						<span class="m-chip m-chip--kind_fact"
							><bdi>{title}</bdi>{#if inline.has(id)}
								· In text{/if}</span
						>
					{:else}
						<button
							class="m-chip m-chip--kind_fact"
							type="button"
							aria-label={`Remove link to ${title}`}
							disabled={locked}
							onclick={() => {
								issue = '';
								draft.links = draft.links.filter((link) => link !== id);
							}}
						>
							<bdi>{title}</bdi><span class="m-icon" aria-hidden="true">close</span>
						</button>
					{/if}
				{/each}
			</div>
		{/if}
		{#if mode === 'suggest'}
			<p role="status">
				{copied && serialized === copied
					? 'Copied. Share with your GM.'
					: 'Copy your proposal to share with your GM.'}
			</p>
		{/if}
		{#if issue}<p role="alert">{issue}</p>{/if}
		{#if conflict && ownsDraft}
			<div class="line">
				<a href={latest} target="_blank" rel="noopener"
					>{original ? 'Open latest page' : 'Open Lore'} in a new tab</a
				>
				<button
					class="m-button m-button--variant_outline"
					type="button"
					disabled={busy}
					onclick={copy}>Copy draft</button
				>
				{#if copied === serialized}<span role="status">Draft copied.</span>{/if}
			</div>
		{/if}
		{#if ownsDraft && manual?.draft === serialized}
			<textarea
				aria-label={mode === 'suggest' ? 'Copy this proposal' : 'Copy this draft'}
				readonly
				rows="6"
				onfocus={(event) => event.currentTarget.select()}
				value={manual.text}></textarea>
		{/if}
		<div class="line">
			{#if mode === 'save' && !dirty && !retry}<button
					class="m-button m-button--variant_text danger"
					type="button"
					disabled={locked || !!selection}
					onclick={remove}>Delete page</button
				>{/if}
			{#if mode === 'create'}<a
					class="m-button m-button--variant_text"
					href={resolve('/w/[world]/lore', { world: encodeURIComponent(world) })}>Cancel</a
				>{:else}
				<button
					class="m-button m-button--variant_text"
					type="button"
					disabled={busy}
					onclick={() => {
						if (confirmLeave()) oncancel();
					}}>Cancel</button
				>
			{/if}
			{#if retry}
				<button
					class="m-button m-button--variant_filled"
					type="button"
					disabled={busy || !ownsDraft}
					onclick={() => retry && send(retry)}
					>Retry {retry.action === 'delete' ? 'deletion' : 'publication'}</button
				>
			{:else}
				<button
					class="m-button m-button--variant_filled"
					type="button"
					disabled={locked || !!selection || (!dirty && (mode === 'save' || mode === 'suggest'))}
					onclick={publish}
					>{mode === 'suggest'
						? 'Copy suggestion'
						: mode === 'restore'
							? 'Restore publicly'
							: 'Publish publicly'}</button
				>
			{/if}
		</div>
	</div>
{/if}

<style>
	.editor,
	fieldset:not([hidden]) {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 14px;
		min-width: 0;
	}
	h1 {
		font: 600 28px/34px var(--font-ui);
	}
	fieldset > button {
		justify-self: start;
	}
	.line {
		display: flex;
		align-items: center;
		gap: 8px;
		flex-wrap: wrap;
	}
	.line > button:last-child:not(.m-chip) {
		margin-inline-start: auto;
	}
	.fact {
		display: grid;
		grid-template-columns: minmax(0, 2fr) minmax(0, 3fr) auto;
		gap: 8px;
	}
	.fact > * {
		min-width: 0;
	}
	textarea[readonly],
	section {
		width: 100%;
		padding: 10px;
		border: 1px solid var(--line);
		border-radius: var(--radius-control);
		background: var(--surface-raised);
		color: var(--ink);
	}
	.danger,
	[role='alert'] {
		color: var(--danger-ink);
	}
	.m-chip {
		height: auto;
		white-space: normal;
		overflow-wrap: anywhere;
		max-width: 100%;
	}
	section {
		scroll-margin-top: calc(var(--chrome-offset, 72px) + 10px);
		padding: 20px;
		overflow-wrap: anywhere;
	}
	h2 {
		margin: 0 0 14px;
		font-family: var(--font-display);
		font-weight: var(--display-weight);
		font-size: calc(32px * var(--display-adjust, 1));
		line-height: 1.1;
		text-transform: var(--display-case);
		letter-spacing: var(--display-tracking);
	}
</style>
