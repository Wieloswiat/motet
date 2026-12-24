<script lang="ts">
	import { localPreferences } from '#lib/motet/local-preferences.svelte.js';
	import WordCount from '#lib/components/WordCount.svelte';
	import RollPicker from '#lib/components/RollPicker.svelte';
	import { notation, rollRequest, type RollRequest } from '#lib/components/dice.js';
	import ProsePreview from '#lib/components/ProsePreview.svelte';
	import { resolve } from '$app/paths';
	import { guardProse, composerKeydown } from '#lib/member-play/leave.js';
	import { onDestroy, onMount, tick } from 'svelte';
	import {
		at_motet_pilot_auth_getsession as getSession,
		at_motet_pilot_listcharacters as listCharacters,
		type at_motet_pilot_createpost
	} from '@motet/lexicons';
	import { query } from '#lib/api.js';
	import { nextTid } from '#lib/tid.js';
	import {
		changeDraft,
		draftKey,
		DraftConflict,
		DraftLimit,
		UnreadableDraft,
		ownCharacter,
		readDraft,
		type Destination,
		type Draft,
		type Reply,
		validReply,
		type SavedDraft
	} from './public-draft.js';

	import type { Place } from '../reading.js';
	import { byteLength } from '#lib/text.js';

	type Props = Destination & {
		player?: string;
		placeOf?: (target: Reply) => Place | undefined;
		blocked: boolean;
		closed: boolean;
		onpost: (
			post: at_motet_pilot_createpost.CreatePostInput,
			onadmitted: () => void
		) => Promise<void>;
	};

	let { author, world, scene, blocked, closed, onpost, player, placeOf }: Props = $props();
	let destination = $derived({ author, world, scene });
	const prefs = localPreferences();
	let body = $state('');
	let tooLong = $derived(byteLength(body) > 65_536);
	let register = $state('in-character');
	let reply = $state.raw<Reply>();
	const parent = $derived(reply && placeOf?.(reply));
	let editor = $state<HTMLTextAreaElement>();
	let panel = $state<HTMLDialogElement>();
	let shortcut = $state<HTMLButtonElement>();
	let expanded = $state(false);
	let folded = $state(false);
	let below = $state(false);

	const tools = [
		{ label: 'Bold', icon: 'format_bold', mark: '*' },
		{ label: 'Italic', icon: 'format_italic', mark: '_' },
		{ label: 'Quote selection', icon: 'format_quote', mark: '“' }
	];

	let speaker = $state('');
	let roll = $state<RollRequest>();
	let character = $derived(register === 'in-character' && speaker ? speaker : undefined);
	let characters = $state<{ name: string; uri: string }[]>();
	let cursor = $state<string>();
	let laterPage = $state(false);
	let saved = $state.raw<SavedDraft | null>(null);
	let unreadable = $state.raw<UnreadableDraft | null>(null);
	let available = $state(false);
	let notice = $state('');
	let action = $state('');
	let busy = $derived(!!action);
	let unsaved = $derived(hasText() && !matches(saved?.draft));
	let attempt: Draft | undefined;
	const controller = new AbortController();
	const { signal } = controller;

	export function hasText(): boolean {
		return !!body.trim();
	}

	$effect(() => {
		const current = panel;

		if (!current) return;

		const observer = new IntersectionObserver(([entry]) => {
			below = !entry.isIntersecting && entry.boundingClientRect.top > 0;
		});

		observer.observe(current);

		return () => observer.disconnect();
	});

	async function openEditor() {
		folded = false;
		await tick();
		editor?.focus({ preventScroll: true });
		panel?.scrollIntoView({ block: 'center' });
	}

	function expand() {
		if (!panel) return;
		panel.close();
		expanded = !expanded;

		if (expanded) panel.showModal();
		else panel.show();
		editor?.focus({ preventScroll: true });
	}

	function fold() {
		if (expanded) expand();
		folded = true;
		void tick().then(() => shortcut?.focus());
	}

	function format(mark: string) {
		if (!editor || busy || closed) return;
		const { selectionStart: start, selectionEnd: end } = editor;
		const closing = mark === '“' ? '”' : mark;

		if (byteLength(body + mark + closing) > 65_536) {
			notice = 'Not enough room for formatting. Your text is unchanged.';

			return;
		}

		notice = '';
		editor.setRangeText(mark + body.slice(start, end) + closing, start, end);
		body = editor.value;
		editor.focus();
		editor.setSelectionRange(start + 1, end + 1);
	}

	function keydown(event: KeyboardEvent) {
		if (event.isComposing || event.repeat) return;

		if (event.key === 'Escape') {
			event.preventDefault();

			if (expanded) expand();
			else fold();

			return;
		}

		const key = event.key.toLowerCase();

		if ((event.ctrlKey || event.metaKey) && !event.altKey && (key === 'b' || key === 'i')) {
			event.preventDefault();
			format(key === 'b' ? '*' : '_');

			return;
		}

		composerKeydown(event);
	}

	export function answer({ uri, cid }: Reply, quote?: string) {
		if (closed || busy || blocked) return;
		const target = { uri, cid };
		void openEditor();

		if (!validReply(target)) {
			notice = 'This post could not be linked.';

			return;
		}

		if (quote !== undefined) {
			// Insert a literal excerpt, not another player's executable Typst.
			const source = quote.trim();
			const line = source.slice(0, 320).split(/[\r\n]/u, 1)[0];
			const excerpt = Array.from(line).slice(0, 160).join('');
			const literal = excerpt.replace(/([\\/#*_`$@<>[\]~])/gu, '\\$1');
			const prefix = `“${literal}${excerpt.length < source.length ? '…' : ''}”\n\n`;

			if (byteLength(prefix + body) > 65_536) {
				notice = 'Not enough room for the quote. Your text is unchanged.';

				return;
			}

			body = prefix + body;
			void tick().then(() => editor?.setSelectionRange(prefix.length, prefix.length));
		}

		reply = target;
		notice = '';
	}

	function matches(draft?: Draft): boolean {
		return (
			draft?.body === body &&
			draft.register === register &&
			draft.character === character &&
			draft.reply?.uri === reply?.uri &&
			draft.reply?.cid === reply?.cid &&
			!!draft.roll === !!roll &&
			draft.roll?.count === roll?.count &&
			draft.roll?.sides === roll?.sides &&
			draft.roll?.modifier === roll?.modifier
		);
	}

	function clearIfUnchanged(draft: Draft): void {
		if (!matches(draft)) return;
		body = '';
		roll = undefined;
		reply = undefined;

		if (expanded) expand();
	}

	function snapshot(): Draft {
		if (saved && matches(saved.draft)) return saved.draft;

		if (attempt && matches(attempt)) return attempt;

		const request = roll && rollRequest(roll);

		if (request === null) throw new Error('Invalid dice request.');

		return { op: nextTid(), body, register, character, reply, roll: request };
	}

	function checkStorage(): void {
		try {
			const raw = localStorage.getItem(draftKey(destination));
			available = raw !== null;

			if (unreadable && unreadable.raw !== raw) {
				unreadable = null;
				notice = '';
			}

			if (saved && saved.raw !== raw) {
				// Another tab may already have posted this draft.
				if (matches(saved.draft)) attempt = saved.draft;
				saved = null;
				notice = 'The saved copy changed in another tab. Your editor is unchanged.';
			}
		} catch {
			notice = 'Draft storage is unavailable in this browser.';
		}
	}

	guardProse(() => unsaved);

	onMount(checkStorage);

	onDestroy(() => controller.abort());

	const boundedFetch: typeof fetch = (input, init) =>
		fetch(input, { ...init, signal: AbortSignal.any([signal, AbortSignal.timeout(5000)]) });

	// A different tab can sign in as another writer while this editor is open.
	async function run(name: string, perform: () => Promise<void> | void): Promise<void> {
		if (busy || blocked) return;

		action = name;
		notice = '';
		let checked = false;

		try {
			const session = await query<getSession.GetSessionOutput>(
				boundedFetch,
				getSession.GetSessionNsid
			);

			if (signal.aborted) return;

			if (session.did !== author) {
				notice = 'Your account changed. Copy any unsaved text, then reload this scene.';

				return;
			}

			checked = true;
			await perform();
		} catch (error) {
			if (!checked) notice = 'Could not verify your account. Check your connection and sign-in.';
			else if (error instanceof DraftLimit)
				notice = 'Draft not saved. Discard a saved copy in another scene to make room.';
			else if (error instanceof UnreadableDraft) {
				saved = null;
				unreadable = error;
				notice = 'This draft cannot be read. You can discard the saved copy to free this space.';
			} else if (error instanceof DraftConflict) {
				checkStorage();
				notice = 'The saved copy changed in another tab. Your editor is unchanged.';
			} else notice = `Could not ${name}. Your text has not been replaced.`;
		} finally {
			action = '';
		}
	}

	function loadCharacters(next?: string): void {
		void run('load characters', async () => {
			const result = await query<listCharacters.ListCharactersOutput>(
				boundedFetch,
				listCharacters.ListCharactersNsid,
				{ cursor: next }
			);

			if (result.characters.some((card) => !ownCharacter(author, card.uri)))
				throw new Error('Character owner mismatch.');

			characters = result.characters.map(({ name, uri }) => ({ name, uri }));
			cursor = result.cursor;
			laterPage = next !== undefined;
		});
	}

	function resume(): void {
		void run('resume the draft', () => {
			if (body) return;

			const copy = readDraft(destination);

			if (!copy) throw new DraftConflict();

			saved = copy;
			unreadable = null;
			body = copy.draft.body;
			register = copy.draft.register;
			speaker = copy.draft.character ?? '';
			reply = copy.draft.reply;
			roll = copy.draft.roll && { ...copy.draft.roll };
		});
	}

	function save(): void {
		void run('save the draft', async () => {
			if (!prefs.current.saveDrafts) return;
			saved = await changeDraft(destination, saved, snapshot(), signal);
			available = true;
		});
	}

	async function discard(): Promise<void> {
		const expected = saved ?? unreadable;

		if (!expected) return;

		await changeDraft(destination, expected, null, signal);

		// Losing cast access can leave newer, unsaved prose in the read-only editor.
		if (closed && saved) clearIfUnchanged(saved.draft);

		saved = null;
		unreadable = null;
		available = false;
	}

	function discardCopy(): void {
		if ((closed || unreadable) && !window.confirm('Permanently discard this saved draft?')) return;
		void run('discard the saved draft', discard);
	}

	function post(event: SubmitEvent): void {
		event.preventDefault();

		if (closed || tooLong) return;

		if (!hasText()) {
			notice = 'Write something before posting.';

			return;
		}

		void run('post', async () => {
			// The admission status is outside the modal.
			if (expanded) expand();
			const sent = snapshot();
			attempt = sent;
			let cleanup: Promise<void> | undefined;

			await onpost({ ...destination, ...sent }, () => {
				if (signal.aborted) return;

				attempt = undefined;
				clearIfUnchanged(sent);

				if (saved?.draft.op === sent.op) {
					cleanup = discard().catch(() => {
						checkStorage();
						notice = 'Your post was admitted. Check the saved draft before using it again.';
					});
				}
			});
			await cleanup;
		});
	}
</script>

<svelte:window
	onstorage={(event) => {
		if (!event.key || event.key === draftKey(destination)) checkStorage();
	}}
/>

{#snippet discardButton()}
	{#if saved || unreadable}
		<button
			type="button"
			class="m-button m-button--variant_text m-button--size_sm"
			disabled={blocked || busy}
			onclick={discardCopy}>Discard saved copy</button
		>
	{/if}
{/snippet}

{#if closed}
	{#if body}
		<pre class="closed-draft">{body}</pre>
		{#if roll}<p class="m-field__help">Requested roll: {notation(roll)}</p>{/if}
	{:else if available && !unreadable}
		<button
			type="button"
			class="m-button m-button--variant_outline m-button--size_sm"
			disabled={blocked || busy}
			onclick={resume}>View saved draft</button
		>
	{/if}
	{@render discardButton()}
{:else}
	{#if (folded || below) && !expanded}
		<div class="dock-bar">
			<button class="dock-write" type="button" bind:this={shortcut} onclick={openEditor}>
				<span class="m-avatar m-avatar--kind_account m-avatar--size_sm" aria-hidden="true"
					>{(player ?? author).replace(/^@/, '')[0]?.toUpperCase()}</span
				>
				<span
					>{body ? 'Continue writing' : available ? 'Open draft controls' : 'Write a post…'}</span
				>
				<span class="m-icon" aria-hidden="true">edit_note</span>
			</button>
		</div>
	{/if}
	<dialog
		bind:this={panel}
		open
		aria-label="Public composer"
		class:folded
		oncancel={(event) => {
			event.preventDefault();
			if (expanded) expand();
		}}
	>
		<form
			class={`m-composer__root m-marked live-composer ${register === 'out-of-character' ? 'live-composer--ooc' : ''}`}
			onsubmit={post}
		>
			<div class="m-composer__head composer-head">
				<span class="m-meta"><span class="m-icon" aria-hidden="true">public</span>Public</span>
				<div class="m-composer__audience">
					<button
						class="m-icon-button m-icon-button--variant_standard m-icon-button--size_sm"
						type="button"
						aria-label={expanded ? 'Close full editor' : 'Full editor'}
						title={expanded ? 'Close full editor' : 'Full editor'}
						onclick={expand}
						><span class="m-icon" aria-hidden="true"
							>{expanded ? 'close_fullscreen' : 'open_in_full'}</span
						></button
					>
					<button
						class="m-icon-button m-icon-button--variant_standard m-icon-button--size_sm"
						type="button"
						aria-label="Put the composer away"
						title="Put the composer away"
						onclick={fold}><span class="m-icon" aria-hidden="true">expand_more</span></button
					>
				</div>
				<label class="m-visually-hidden" for="post-register">Posting as</label>
				<select
					id="post-register"
					class="m-field__control register-select"
					bind:value={register}
					disabled={busy}
				>
					<option value="in-character">In character</option>
					<option value="out-of-character">Out of character</option>
				</select>
				{#if register === 'in-character'}
					{#if characters?.length || speaker}
						<label class="m-visually-hidden" for="post-character">Character</label>
						<select
							id="post-character"
							class="m-field__control register-select"
							bind:value={speaker}
							disabled={busy}
						>
							<option value="">No character</option>
							{#if speaker && !characters?.some((card) => card.uri === speaker)}
								<option value={speaker}>Saved character · {speaker.split('/').at(-1)}</option>
							{/if}
							{#each characters ?? [] as card (card.uri)}
								<option value={card.uri}>{card.name}</option>
							{/each}
						</select>
					{:else if characters}
						<a
							class="m-button m-button--variant_text m-button--size_sm"
							href={resolve('/characters')}>Create a character</a
						>
					{/if}
					{#if laterPage}
						<button
							type="button"
							class="m-button m-button--variant_text m-button--size_sm"
							disabled={blocked || busy}
							onclick={() => loadCharacters()}>First page</button
						>
					{/if}
					{#if !characters || cursor}
						<button
							type="button"
							class="m-button m-button--variant_text m-button--size_sm"
							disabled={blocked || busy}
							onclick={() => loadCharacters(cursor)}
							>{cursor ? 'More characters' : 'Choose character'}</button
						>
					{/if}
				{/if}
			</div>
			{#if reply}
				<div class="replying">
					<span class="m-icon" aria-hidden="true">reply</span>
					<span
						>Replying to {parent
							? `place ${parent.seq + 1} · epoch ${parent.epoch}`
							: `post ${reply.uri.split('/').at(-1)}`}</span
					>
					<button
						type="button"
						class="m-icon-button m-icon-button--variant_standard m-icon-button--size_sm"
						aria-label="Remove reply"
						disabled={busy}
						onclick={() => (reply = undefined)}
						><span class="m-icon" aria-hidden="true">close</span></button
					>
				</div>
			{/if}
			<div class="composer-body">
				<label class="m-visually-hidden" for="post-body">Write a post</label>
				<textarea
					id="post-body"
					autocomplete="off"
					class="m-composer__editor"
					bind:value={body}
					lang={prefs.writingLanguage || undefined}
					style:font-family={prefs.current.mono ? 'var(--font-mono)' : undefined}
					spellcheck={prefs.current.spellcheck}
					maxlength="65536"
					bind:this={editor}
					placeholder="Write a post…"
					rows="4"
					required
					aria-describedby="post-format-help"
					onkeydown={keydown}
					disabled={busy}></textarea>
			</div>
			{#if tooLong}
				<p role="alert">This post is too long. Shorten it before posting.</p>
			{/if}
			<div class="m-composer__foot composer-foot">
				<div class="m-composer__tools" role="group" aria-label="Formatting">
					{#each tools as tool (tool.mark)}
						<button
							type="button"
							class="m-icon-button m-icon-button--variant_standard m-icon-button--size_sm"
							title={tool.label}
							aria-label={tool.label}
							disabled={busy}
							onclick={() => format(tool.mark)}
							><span class="m-icon" aria-hidden="true">{tool.icon}</span></button
						>
					{/each}
				</div>
				<RollPicker bind:roll disabled={blocked || busy} />
				<ProsePreview source={body} />
				{#if prefs.current.words}<WordCount {body} language={prefs.writingLanguage} />{/if}
				{#if !available || (saved && body)}
					{#if prefs.current.saveDrafts}
						<button
							type="button"
							class="m-button m-button--variant_outline m-button--size_sm"
							disabled={blocked || busy || !unsaved || (!!roll && !rollRequest(roll))}
							onclick={save}>Save draft</button
						>
					{/if}
				{:else}
					<button
						type="button"
						class="m-button m-button--variant_outline m-button--size_sm"
						disabled={blocked || busy || !!body}
						onclick={resume}>Resume draft</button
					>
				{/if}
				{@render discardButton()}
				<div class="m-composer__submit">
					<button
						type="submit"
						class="m-button m-button--variant_filled"
						disabled={blocked || busy || tooLong}
					>
						<span class="m-icon" aria-hidden="true">send</span>{action === 'post'
							? 'Posting…'
							: 'Post'}
					</button>
				</div>
			</div>
		</form>
		<p class="m-field__help" id="post-format-help">
			Posting publishes the text on your public account, even if this World refuses it.
			{#if prefs.current.saveDrafts}
				Saved drafts stay in this browser after sign-out. Avoid shared devices.
			{:else}
				Draft saving is off in <a href={resolve('/settings#writing')}>Writing settings</a>.
			{/if}
		</p>
		{@render draftStatus()}
	</dialog>
{/if}
{#if closed || folded}{@render draftStatus()}{/if}
{#snippet draftStatus()}
	<p class="m-field__help" aria-live="polite">
		{#if notice}{notice}
		{:else if saved}{matches(saved.draft)
				? 'Draft saved in this browser.'
				: 'An earlier draft is saved. Changes are not saved automatically.'}
		{:else if available}{body
				? 'A draft is saved. Empty the editor to resume it.'
				: 'A draft is saved in this browser.'}
		{/if}
	</p>
{/snippet}

<style>
	dialog {
		position: static;
		margin: 0;
		width: 100%;
		max-width: none;
		border: 0;
		padding: 0;
		color: var(--ink);
		background: transparent;
	}
	dialog.folded {
		display: none;
	}
	dialog:modal {
		position: fixed;
		inset: 0;
		margin: auto;
		max-height: calc(100dvh - 24px);
		width: min(920px, 96vw);
		padding: 8px;
		background: var(--surface);
		border-radius: var(--radius-lg);
	}
	dialog::backdrop {
		background: var(--scrim);
	}
	dialog:modal textarea {
		height: 55dvh;
	}
	dialog p {
		margin: 10px 12px;
	}
	.live-composer {
		grid-template-rows: auto;
	}
	.dock-bar {
		position: sticky;
		bottom: max(12px, env(safe-area-inset-bottom));
		z-index: 6;
		padding: 6px;
		border: 1px solid var(--line);
		border-radius: var(--frame-radius, var(--radius-lg));
		background: var(--surface-raised);
		box-shadow: var(--elevation-3), var(--edge-light);
	}
	.dock-write,
	.replying {
		display: flex;
		align-items: center;
		gap: 12px;
		color: var(--ink-muted);
	}
	.dock-write {
		font: 400 15px/20px var(--font-ui);
		width: 100%;
		padding: 6px;
		min-height: 44px;
		background: transparent;
		border: 0;
		border-radius: var(--radius-md);
		cursor: pointer;
	}
	.dock-write:hover {
		background: var(--surface-quiet);
	}
	.dock-write .m-icon {
		margin-inline-start: auto;
	}
	.replying {
		font: var(--text-ui-meta);
		padding-inline: 16px;
		overflow-wrap: anywhere;
	}
	.m-composer__audience {
		order: 1;
	}
	.m-composer__editor {
		min-height: 104px;
	}
	.live-composer--ooc textarea {
		font-family: var(--font-ui);
	}
	@media (max-width: 600px) {
		.m-icon-button {
			min-width: 40px;
			min-height: 44px;
		}
	}
	.closed-draft {
		white-space: pre-wrap;
		overflow-wrap: anywhere;
		font-family: var(--font-reading);
	}
	.live-composer--ooc {
		background-color: var(--surface-quiet);
	}
	.composer-head {
		gap: 6px;
		flex-wrap: wrap;
		padding-inline: 14px;
		padding-block: 10px;
	}
	.register-select {
		width: auto;
		max-width: 100%;
		min-height: 34px;
		padding-block: 4px;
	}
	.composer-body {
		min-width: 0;
	}
	.composer-foot {
		flex-wrap: wrap;
		padding-inline: 14px;
		padding-block: 10px;
	}
</style>
