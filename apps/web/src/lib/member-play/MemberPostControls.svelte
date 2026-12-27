<script lang="ts">
	import { byteLength } from '#lib/text.js';
	import DraftControls from './DraftControls.svelte';
	import PrivateEditor from './prose/PrivateEditor.svelte';
	import type { Place } from './api.js';
	import { rollRequest, type RollRequest } from '#lib/components/dice.js';
	import { onDestroy, onMount, tick, untrack } from 'svelte';
	import { XrpcError } from '#lib/api.js';
	import type { MemberRole } from './characters.js';
	import { guardProse } from './leave.js';
	import {
		checkMemberPost,
		sendMemberPost,
		storedPostAttempt,
		storePostAttempt,
		type AuthorProgress,
		type PostDraft,
		type Refusal,
		type Register
	} from './post.js';

	let {
		actor,
		selection,
		memberRoles,
		archived = false,
		readerBusy = false,
		concealed: hidden = false,
		protectedDraft = false,
		pausedSelection,
		onsenderror,
		onrefresh
	}: {
		actor: string;
		selection: string | null;
		memberRoles?: MemberRole[];
		archived?: boolean;
		readerBusy?: boolean;
		concealed?: boolean;
		protectedDraft?: boolean;
		pausedSelection?: string;
		onsenderror?: (selection: string, code: string, status: number) => void;
		onrefresh?: (place?: Place) => Promise<void>;
	} = $props();

	let attempt = $state<string | null>(null);
	let body = $state('');
	let recovery = $state('');
	let roll = $state<RollRequest>();
	let register = $state<Register>('in-character');
	let character = $state('');
	const roles = $derived(memberRoles?.filter((role) => role.author === actor) ?? []);
	let sent = $state.raw<PostDraft | null>(null);
	let sentSelection = $state<string | null>(null);
	let progress = $state.raw<AuthorProgress | null>(null);
	let busy = $state(false);
	let issue = $state('');
	let abandon = $state(false);
	let editor = $state<PrivateEditor>();
	let drafts = $state<DraftControls>();
	let active = true;
	let previousSelection = $state<string | null>(null);

	const viewer = untrack(() => actor);
	const concealed = $derived(hidden || actor !== viewer);
	const canWrite = $derived(!!selection && !archived && !concealed);
	const draftText = $derived(recovery || (selection && archived ? body : ''));
	const confirmLeave = guardProse(() => !!recovery || (!!body.trim() && !drafts?.matches(body)));

	// Keep only the writer's text. A new selection cannot inherit a sendable draft.
	export function recoverText(): void {
		if (body.trim()) recovery = body;
	}

	export function recovering(): boolean {
		return !!recovery;
	}

	export function canLeave(): boolean {
		if (!confirmLeave()) return false;
		// Cancelling a scene choice can await a reply before the editor unmounts.
		drafts?.clear();

		return true;
	}

	export function isBusy(): boolean {
		return busy || !!drafts?.isBusy();
	}

	function ready(): boolean {
		return (
			active &&
			canWrite &&
			selection === previousSelection &&
			attempt === null &&
			!readerBusy &&
			!isBusy() &&
			!document.hidden
		);
	}

	export function canQuote(): boolean {
		return !!editor && ready();
	}

	export function quote(text: string): void {
		if (canQuote()) editor?.quote(text);
		else if (active && canWrite && editor && attempt === null && !document.hidden) {
			issue = 'Finish checking the scene or draft, then quote again.';
		}
	}

	const refusal: Record<Refusal, string> = {
		UnknownScene: 'This scene is no longer available.',
		SceneClosed: 'This scene is closed.',
		InvalidCharacter: 'Choose a character assigned to you in this scene.',
		NotInCast: 'Only cast members can post in this scene.',
		Suspended: 'This account cannot post in this World right now.',
		AlreadyAdmitted: 'This version can’t be submitted again.',
		StaleEdit: 'An earlier version changed before this could be submitted.',
		SceneChanged: 'The scene changed before this could be submitted.'
	};

	const descriptions = {
		prepared: 'The post hasn’t been confirmed as sent.',
		writeUnconfirmed: 'We haven’t confirmed that the post was saved.',
		awaitingAdmission: 'Waiting for the World to admit this post.',
		admissionUnconfirmed: 'We haven’t confirmed the World’s decision.'
	};

	const published = $derived(
		progress?.status === 'admitted' && progress.published === true
			? { epoch: progress.epoch, seq: progress.seq }
			: undefined
	);

	const awaitingPublication = $derived(progress?.status === 'admitted' && !published);
	const complete = $derived(!!published || progress?.status === 'refused');

	const canRetry = $derived(
		awaitingPublication ||
			progress?.status === 'writeUnconfirmed' ||
			progress?.status === 'awaitingAdmission' ||
			progress?.status === 'admissionUnconfirmed'
	);

	const canResend = $derived(
		canWrite &&
			!issue &&
			sent !== null &&
			sent.selection === selection &&
			(progress?.status === 'prepared' || progress?.status === 'writeUnconfirmed')
	);

	onMount(() => {
		attempt = storedPostAttempt(actor);
	});

	onDestroy(() => {
		active = false;
	});

	$effect(() => {
		// A failed page read hides the editor without authorizing another send.
		const target = selection ?? pausedSelection ?? null;

		if (target === untrack(() => previousSelection)) return;
		previousSelection = target;
		body = '';
		register = 'in-character';
		character = '';
		roll = undefined;
		sent = null;
		sentSelection = null;

		if (!attempt) issue = '';
	});

	function validProgress(reply: AuthorProgress): boolean {
		if (reply.status === 'admitted') {
			return (
				Number.isInteger(reply.epoch) &&
				reply.epoch >= 0 &&
				reply.epoch <= 0xffff_ffff &&
				Number.isSafeInteger(reply.seq) &&
				reply.seq >= 0
			);
		}

		return reply.status === 'refused'
			? Object.hasOwn(refusal, reply.reason)
			: Object.hasOwn(descriptions, reply.status);
	}

	async function report(request: () => Promise<AuthorProgress>, sendingTo?: string): Promise<void> {
		busy = true;
		issue = '';
		abandon = false;

		try {
			const reply = await request();

			if (!active) return;

			if (!validProgress(reply)) throw new Error('Unconfirmed post result');
			progress = reply;

			if (reply.status === 'admitted') {
				recovery = '';
				body = '';
				roll = undefined;
				sent = null;
			}
		} catch (error) {
			if (!active) return;

			const fault = error instanceof XrpcError ? error : null;
			const code = fault?.error;

			// An account mismatch also rejects body-free checks with no known scene.
			if (fault?.status === 401 || code === 'AuthRequired') {
				window.dispatchEvent(new Event('motet:stale-account'));

				return;
			}

			if (fault && sendingTo && sendingTo === sentSelection)
				onsenderror?.(sendingTo, fault.error, fault.status);

			if (code === 'ConsentRequired') {
				issue = 'Posting access could not be confirmed. Check your account and scene access.';
			} else if (code === 'PrivatePostInUse') {
				issue = 'This post is still being checked. Check its result in a moment.';
			} else {
				issue = 'We couldn’t confirm this attempt. Check post status.';
			}
		} finally {
			if (active) busy = false;
		}
	}

	async function post(event: SubmitEvent): Promise<void> {
		event.preventDefault();

		if (!selection || !ready()) return;

		if (!body.trim()) {
			issue = 'Write something before posting.';

			return;
		}

		if (byteLength(body) > 65_536) {
			issue = 'This post is too long. Shorten it before posting.';

			return;
		}

		const request = roll && rollRequest(roll);

		if (request === null) {
			issue = 'Check the dice count, sides and modifier.';

			return;
		}

		let memberCharacter: string | undefined;

		if (register === 'in-character' && roles.length) {
			memberCharacter =
				roles.length === 1 ? roles[0].id : roles.find(({ id }) => id === character)?.id;

			if (!memberCharacter) {
				issue = refusal.InvalidCharacter;

				return;
			}
		}

		const id = crypto.randomUUID();
		const draft = { attempt: id, selection, body, register, memberCharacter, roll: request };
		attempt = id;
		sent = draft;
		sentSelection = selection;
		storePostAttempt(actor, id);
		await report(() => sendMemberPost(actor, draft), draft.selection);
	}

	async function check(action: 'status' | 'retry'): Promise<void> {
		if (
			concealed ||
			!attempt ||
			busy ||
			!active ||
			document.hidden ||
			(action === 'retry' && !canRetry)
		)
			return;

		const id = attempt;
		// Only a retry checks live scene access. A restored UUID has no known scene.
		const target = action === 'retry' && sentSelection ? sentSelection : undefined;
		await report(() => checkMemberPost(actor, action, id), target);
	}

	async function resend(): Promise<void> {
		if (!sent || readerBusy || busy || !canResend || !active || document.hidden) return;

		const draft = sent;
		await report(() => sendMemberPost(actor, draft), draft.selection);
	}

	async function refresh(): Promise<void> {
		if (
			!published ||
			!selection ||
			sentSelection !== selection ||
			!onrefresh ||
			concealed ||
			readerBusy ||
			isBusy() ||
			!active ||
			document.hidden
		)
			return;

		busy = true;
		issue = '';

		try {
			await onrefresh(published);
		} catch {
			if (active) issue = 'Your post was published. We couldn’t refresh the scene.';
		} finally {
			if (active) busy = false;
		}
	}

	function forget(): void {
		if (concealed || busy) return;

		attempt = null;
		character = '';
		progress = null;
		sent = null;
		sentSelection = null;
		issue = '';
		abandon = false;
		storePostAttempt(actor, null);
		void tick().then(() => editor?.focus());
	}
</script>

{#snippet draftActions()}
	{#if selection}
		{#key selection}
			<DraftControls
				bind:this={drafts}
				{actor}
				id={selection}
				{archived}
				readerBusy={readerBusy || busy}
				{body}
				onrestore={(text) => {
					body = text;
					issue = '';
					editor?.focus();
				}}
				ondenied={onsenderror}
			/>
		{/key}
	{/if}
{/snippet}

{#if !concealed && draftText}
	<section class="compose-section" aria-labelledby="recovery-title">
		<h2 id="recovery-title">Your draft text</h2>
		<p>
			{recovery ? 'Copy this text before checking access again. ' : ''}{protectedDraft
				? 'Your latest edits may not be saved.'
				: 'It’s only in this tab.'}
		</p>
		<textarea
			class="m-composer__editor"
			aria-labelledby="recovery-title"
			rows="8"
			autocomplete="off"
			readonly
			spellcheck="false"
			value={draftText}
			onfocus={(event) => event.currentTarget.select()}></textarea>
		{#if recovery}
			<button
				class="m-button m-button--variant_outline"
				type="button"
				onclick={() => {
					if (window.confirm('Discard your draft text?')) recovery = '';
				}}>Discard draft text</button
			>
		{/if}
	</section>
{/if}
{#if !concealed && archived && protectedDraft}
	{@render draftActions()}
{/if}
{#if !concealed && (canWrite || attempt)}
	<section aria-labelledby="private-composer" class="compose-section" aria-busy={busy}>
		<h2 id="private-composer" class:m-visually-hidden={canWrite && !attempt}>
			{canWrite ? 'Write a post' : 'Your last post'}
		</h2>
		{#if canWrite && attempt === null}
			<!-- Keep native undo history in the scene where the writer made the edit. -->
			{#key selection}
				<PrivateEditor
					bind:this={editor}
					bind:body
					bind:register
					bind:character
					bind:roll
					bind:issue
					{roles}
					draft={protectedDraft ? draftActions : undefined}
					draftBusy={readerBusy || drafts?.isBusy()}
					onsubmit={post}
				/>
			{/key}
		{/if}
		{#if attempt && !progress && !issue}
			<p role="status">
				{busy ? 'Waiting for confirmation…' : 'Check your last post before starting another.'}
			</p>
		{/if}
		{#if progress}
			<p role="status">
				{#if progress.status === 'refused'}
					Refused: {refusal[progress.reason]}
				{:else if progress.status === 'admitted'}
					{published ? 'Admitted and published.' : 'Admitted. Publication hasn’t been confirmed.'}
				{:else}
					{descriptions[progress.status]}
				{/if}
			</p>
		{/if}
		{#if protectedDraft && published && canWrite && sentSelection === selection}
			<p class="m-field__help">
				Posting keeps any saved draft. To delete it, choose Write another post, then Load draft.
			</p>
		{/if}
		{#if issue && attempt}<p role="alert" class="issue">{issue}</p>{/if}
		{#if attempt}
			<div class="post-actions">
				{#if !complete}
					<button
						class="m-button m-button--variant_outline"
						type="button"
						onclick={() => check('status')}
						disabled={busy}>Check post status</button
					>
				{/if}
				{#if canRetry}
					<button
						class="m-button m-button--variant_outline"
						type="button"
						onclick={() => check('retry')}
						disabled={busy}
						>{awaitingPublication ? 'Check publication' : 'Check and retry admission'}</button
					>
				{/if}
				{#if canResend}
					<button
						class="m-button m-button--variant_outline"
						type="button"
						onclick={resend}
						disabled={busy || readerBusy}>Send the same draft again</button
					>
				{/if}
				{#if published && selection && sentSelection === selection && onrefresh}
					<button
						class="m-button m-button--variant_filled"
						type="button"
						onclick={refresh}
						disabled={readerBusy || isBusy()}
						><span class="m-icon" aria-hidden="true">refresh</span>Refresh scene</button
					>
				{/if}
				{#if complete}
					<button
						class="m-button m-button--variant_text"
						type="button"
						onclick={forget}
						disabled={busy}
						>{published && canWrite ? 'Write another post' : 'Dismiss post result'}</button
					>
				{:else if abandon}
					<p>Stopping the check won’t undo a post that was already sent.</p>
					<button
						class="m-button m-button--variant_text"
						type="button"
						onclick={forget}
						disabled={busy}>Stop checking</button
					>
				{:else}
					<button
						class="m-button m-button--variant_text"
						type="button"
						onclick={() => (abandon = true)}
						disabled={busy}>Forget this request</button
					>
				{/if}
			</div>
		{/if}
	</section>
{/if}

<style>
	.compose-section {
		width: 100%;
		min-width: 0;
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 12px;
	}
	h2 {
		margin: 0;
		font: 600 15px/20px var(--font-ui);
		color: var(--ink);
	}
	.compose-section > textarea {
		border: 1px solid var(--line);
		border-radius: var(--radius-md);
		resize: vertical;
	}
	.post-actions {
		display: flex;
		flex-wrap: wrap;
		gap: 8px;
		align-items: baseline;
	}
	.issue {
		color: var(--danger-ink);
	}
</style>
