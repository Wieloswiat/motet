<script lang="ts">
	import RollPicker from '#lib/components/RollPicker.svelte';
	import { notation, rollRequest, type RollRequest } from '#lib/components/dice.js';
	import ProsePreview from '#lib/components/ProsePreview.svelte';
	import { resolve } from '$app/paths';
	import { guardProse, composerKeydown } from '#lib/member-play/leave.js';
	import { onDestroy, onMount } from 'svelte';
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
		type SavedDraft
	} from './public-draft.js';

	type Props = Destination & {
		blocked: boolean;
		closed: boolean;
		onpost: (
			post: at_motet_pilot_createpost.CreatePostInput,
			onadmitted: () => void
		) => Promise<void>;
	};

	let { author, world, scene, blocked, closed, onpost }: Props = $props();
	let destination = $derived({ author, world, scene });
	let body = $state('');
	let tooLong = $derived(new TextEncoder().encode(body).length > 65_536);
	let register = $state('in-character');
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

	function matches(draft?: Draft): boolean {
		return (
			draft?.body === body &&
			draft.register === register &&
			draft.character === character &&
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
	}

	function snapshot(): Draft {
		if (saved && matches(saved.draft)) return saved.draft;

		if (attempt && matches(attempt)) return attempt;

		const request = roll && rollRequest(roll);

		if (request === null) throw new Error('Invalid dice request.');

		return { op: nextTid(), body, register, character, roll: request };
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
			roll = copy.draft.roll && { ...copy.draft.roll };
		});
	}

	function save(): void {
		void run('save the draft', async () => {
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
	<form
		class={`m-composer__root live-composer ${register === 'out-of-character' ? 'live-composer--ooc' : ''}`}
		onsubmit={post}
	>
		<div class="m-composer__head composer-head">
			<span class="m-meta"><span class="m-icon" aria-hidden="true">public</span>Public</span>
			<label class="m-field__label" for="post-register">Posting as</label>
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
					<label class="m-field__label" for="post-character">Character</label>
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
					<a class="m-button m-button--variant_text m-button--size_sm" href={resolve('/characters')}
						>Create a character</a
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
		<div class="composer-body">
			<label class="m-visually-hidden" for="post-body">Write a post</label>
			<textarea
				id="post-body"
				autocomplete="off"
				class="m-composer__editor"
				bind:value={body}
				maxlength="65536"
				rows="8"
				required
				aria-describedby="post-format-help"
				onkeydown={composerKeydown}
				disabled={busy}></textarea>
		</div>
		{#if tooLong}
			<p role="alert">This post is too long. Shorten it before posting.</p>
		{/if}
		<ProsePreview source={body} />
		<RollPicker bind:roll disabled={blocked || busy} />
		<div class="m-composer__foot composer-foot">
			{#if !available || (saved && body)}
				<button
					type="button"
					class="m-button m-button--variant_outline m-button--size_sm"
					disabled={blocked || busy || !unsaved || (!!roll && !rollRequest(roll))}
					onclick={save}>Save draft</button
				>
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
					{action === 'post' ? 'Posting…' : 'Post'}
				</button>
			</div>
		</div>
	</form>

	<p class="m-field__help" id="post-format-help">
		Posting publishes the text on your public account, even if this World refuses it. Saved drafts
		stay in this browser after sign-out. Avoid shared devices.
	</p>
{/if}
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

<style>
	.closed-draft {
		white-space: pre-wrap;
		overflow-wrap: anywhere;
		font-family: var(--font-reading);
	}
	.live-composer--ooc {
		background-color: var(--surface-quiet);
	}
	.composer-head {
		justify-content: space-between;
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
