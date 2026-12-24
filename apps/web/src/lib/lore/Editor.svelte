<script lang="ts">
	import { resolve } from '$app/paths';
	import {
		at_motet_pilot_editlore as api,
		type at_motet_pilot_loredefs as lore
	} from '@motet/lexicons';
	import { onDestroy, untrack } from 'svelte';
	import { procedure, XrpcError } from '#lib/api.js';
	import { guardProse } from '#lib/member-play/leave.js';
	import { localPreferences } from '#lib/motet/local-preferences.svelte.js';
	import { byteLength } from '#lib/text.js';
	import Article from './Article.svelte';
	import { article } from './article.js';
	import { ancestors } from './pages.js';

	let {
		world,
		actor,
		pages,
		entry,
		mode,
		oncancel
	}: {
		world: string;
		actor: string;
		pages: lore.Summary[];
		entry?: lore.Entry;
		mode: 'create' | 'save' | 'suggest' | 'restore';
		oncancel: () => void;
	} = $props();

	const index = $derived(new Map(pages.map((page) => [page.page, page])));
	const prefs = localPreferences();
	const controller = new AbortController();

	onDestroy(() => controller.abort());

	// Pin the revision at the start of editing, even if a newer one reaches the surrounding page.
	const original = untrack(() => entry);
	const revision = untrack(() => (original ? index.get(original.page)?.cid : undefined));

	const parents = $derived(
		pages.filter(
			(p) =>
				p.page !== original?.page && !ancestors(p, index).some((a) => a.page === original?.page)
		)
	);

	let draft = $state<lore.Content>({
		title: original?.title ?? '',
		parent: original?.parent,
		body: original?.body ?? '',
		info: original?.info.map(({ label, value }) => ({ label, value })) ?? [],
		links: original?.links.slice() ?? []
	});

	const start = JSON.stringify(untrack(() => draft));
	let busy = $state(false);
	let retry = $state.raw<api.EditLoreInput>();
	let saved = $state.raw<api.EditLoreOutput>();
	let preview = $state(false);
	let issue = $state('');
	let copied = $state('');
	let manual = $state('');
	const serialized = $derived(JSON.stringify(draft));
	const dirty = $derived(serialized !== start);
	const locked = $derived(busy || !!retry || !!saved);

	const confirmLeave = guardProse(
		() => !saved && (!!retry || busy || (dirty && serialized !== copied))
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

		if (draft.parent && !parents.some((p) => p.page === draft.parent))
			return 'Choose a different parent page.';

		if (draft.links.some((id) => !index.has(id))) return 'Remove links to unavailable pages.';

		return '';
	}

	async function copy() {
		if (!original) return;

		const link = resolve(`/w/[world]/lore?page=${encodeURIComponent(original.page)}`, {
			world: encodeURIComponent(world)
		});

		const lines = [`Suggested edit: ${location.origin}${link}`, draft.title];

		if (draft.parent) lines.push(`Parent: ${index.get(draft.parent)?.title}`);

		for (const fact of draft.info) lines.push(`${fact.label}: ${fact.value}`);

		for (const id of draft.links) lines.push(`Related: ${index.get(id)?.title}`);
		lines.push('', draft.body);
		const text = lines.join('\n');
		busy = true;

		try {
			await navigator.clipboard.writeText(text);
			copied = serialized;
		} catch {
			manual = text;
		} finally {
			busy = false;
		}
	}

	function publish() {
		if (locked) return;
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
				links: draft.links.slice(),
				info: draft.info.map(({ label, value }) => ({ label: label.trim(), value: value.trim() })),
				title: draft.title.trim(),
				parent: draft.parent || undefined
			}
		});
	}

	function remove() {
		if (locked || mode !== 'save' || !original || !revision || dirty) return;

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

		if (busy || signal.aborted || saved) return;
		busy = true;
		issue = '';
		retry = undefined;

		try {
			const result = await procedure<api.EditLoreInput, api.EditLoreOutput>(
				api.EditLoreNsid,
				input,
				AbortSignal.any([signal, AbortSignal.timeout(45000)])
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
		} catch (error) {
			if (signal.aborted) return;
			const code = error instanceof XrpcError ? error.error : '';

			if (code === 'Forbidden' || code === 'AuthRequired' || code === 'OAuthSessionRequired')
				issue = 'Check your account and World permissions before trying again.';
			else if (code === 'Conflict' || code === 'NotFound')
				issue = 'The page or its links changed. Check the latest version before trying again.';
			else if (code === 'InvalidRequest') issue = 'Check the title, text, facts and linked pages.';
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
		<h1>
			{mode === 'create'
				? 'New lore page'
				: mode === 'suggest'
					? 'Suggest an edit'
					: mode === 'restore'
						? 'Restore revision'
						: 'Edit page'}
		</h1>
		{#if mode === 'restore' && original}<p>From {prefs.dateLabel(original.updatedAt)}</p>{/if}
		<fieldset
			disabled={locked}
			oninput={() => {
				issue = '';
				manual = '';
				copied = '';
			}}
		>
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
				<label class="m-field__root"
					><span class="m-field__label">Parent page</span>
					<select bind:value={draft.parent}>
						<option value={undefined}>Top level</option>
						{#if draft.parent && !parents.some((p) => p.page === draft.parent)}<option
								value={draft.parent}>Unavailable</option
							>{/if}
						{#each parents as parent (parent.page)}<option value={parent.page}
								>{parent.title}</option
							>{/each}
					</select>
				</label>
			{/if}
			<label class="m-textarea__root">
				<span class="m-field__label">Page text</span>
				<textarea
					class="m-textarea__control m-textarea__control--face_reading"
					rows="12"
					maxlength="16384"
					style="--rows:12"
					bind:value={draft.body}
					lang={prefs.writingLanguage}
					spellcheck={prefs.current.spellcheck}
					placeholder="Leave blank for a stub"></textarea>
			</label>
			<div class="line">
				<details>
					<summary>Formatting</summary>
					<p>
						Start a heading with <code>## Heading</code>. For tables, write
						<code>|Name|Value|</code>
						on each line, headings first. Start a spoiler with <code>:::spoiler Topic</code> and end
						with <code>:::</code> on its own line.
					</p>
				</details>
				<button
					class="m-button m-button--variant_text m-button--size_sm"
					type="button"
					aria-expanded={preview}
					onclick={() => (preview = !preview)}>{preview ? 'Hide preview' : 'Preview'}</button
				>
			</div>
			{#if preview}<section aria-label="Page preview">
					<Article blocks={article(draft.body)} />
				</section>{/if}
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
			{#if pages.some((p) => p.page !== original?.page) || draft.links.length}
				<label class="m-field__root"
					><span class="m-field__label">Related pages</span>
					<select
						disabled={draft.links.length >= 16}
						onchange={(event) => {
							const control = event.currentTarget;
							if (control.value) draft.links.push(control.value);
							control.value = '';
						}}
					>
						<option value="">Add link</option>
						{#each pages as page (page.page)}
							{#if page.page !== original?.page && !draft.links.includes(page.page)}<option
									value={page.page}>{page.title}</option
								>{/if}
						{/each}
					</select>
				</label>
				<div class="line">
					{#each draft.links as link, i (link)}
						<button
							type="button"
							class="m-chip m-chip--kind_fact"
							aria-label={`Remove link to ${index.get(link)?.title ?? `page ${i + 1}`}`}
							onclick={() => draft.links.splice(i, 1)}
							>{index.get(link)?.title ?? 'Unavailable'}<span class="m-icon" aria-hidden="true"
								>close</span
							></button
						>
					{/each}
				</div>
			{/if}
		</fieldset>
		{#if mode === 'suggest'}
			<p role="status">
				{copied && serialized === copied
					? 'Copied. Share with your GM.'
					: 'Copy your proposal to share with your GM.'}
			</p>
			{#if manual}<textarea aria-label="Copy this proposal" readonly value={manual}></textarea>{/if}
		{/if}
		{#if issue}<p role="alert">{issue}</p>{/if}
		<div class="line">
			{#if mode === 'save' && !dirty && !retry}<button
					class="m-button m-button--variant_text danger"
					type="button"
					disabled={busy}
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
					onclick={() => retry && send(retry)}
					>Retry {retry.action === 'delete' ? 'deletion' : 'publication'}</button
				>
			{:else}
				<button
					class="m-button m-button--variant_filled"
					type="button"
					disabled={locked || (!dirty && (mode === 'save' || mode === 'suggest'))}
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
	fieldset {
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
	select,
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
	summary {
		color: var(--accent-ink);
		cursor: pointer;
	}
</style>
