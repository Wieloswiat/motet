<script lang="ts">
	import { localPreferences } from '#lib/motet/local-preferences.svelte.js';
	import WordCount from '#lib/components/WordCount.svelte';
	import RollPicker from '#lib/components/RollPicker.svelte';
	import { rollRequest, type RollRequest } from '#lib/components/dice.js';
	import { onDestroy, onMount, tick } from 'svelte';
	import { XrpcError } from '#lib/api.js';
	import type { MemberRole } from './characters.js';
	import { guardProse, composerKeydown } from './leave.js';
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
		pausedSelection,
		onsenderror,
		onrefresh
	}: {
		actor: string;
		selection: string | null;
		memberRoles?: MemberRole[];
		archived?: boolean;
		pausedSelection?: string;
		onsenderror?: (selection: string, code: string) => void;
		onrefresh?: () => Promise<void>;
	} = $props();

	let attempt = $state<string | null>(null);
	const prefs = localPreferences();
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
	let editor = $state<HTMLTextAreaElement | null>(null);
	let active = true;
	let previousSelection: string | null = null;

	const canWrite = $derived(!!selection && !archived);
	const draftText = $derived(recovery || (selection && archived ? body : ''));
	const confirmLeave = guardProse(() => !!body.trim() || !!recovery);

	// Keep only the writer's text. A new selection cannot inherit a sendable draft.
	export function recoverText(): void {
		if (body.trim()) recovery = body;
	}

	export function recovering(): boolean {
		return !!recovery;
	}

	export function canLeave(): boolean {
		return confirmLeave();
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

	const published = $derived(progress?.status === 'admitted' && progress.published === true);
	const awaitingPublication = $derived(progress?.status === 'admitted' && !published);
	const complete = $derived(published || progress?.status === 'refused');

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

		if (target === previousSelection) return;
		previousSelection = target;
		body = '';
		register = 'in-character';
		character = '';
		roll = undefined;
		sent = null;
		sentSelection = null;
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

			const code = error instanceof XrpcError ? error.error : '';

			if (sendingTo) onsenderror?.(sendingTo, code);

			if (code === 'ConsentRequired' || code === 'AuthRequired') {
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

		if (busy || attempt !== null || !selection || archived || !active || document.hidden) return;

		if (!body.trim()) {
			issue = 'Write something before posting.';

			return;
		}

		if (new TextEncoder().encode(body).length > 65_536) {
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
		if (!attempt || busy || !active || document.hidden || (action === 'retry' && !canRetry)) return;

		const id = attempt;
		await report(() => checkMemberPost(actor, action, id));
	}

	async function resend(): Promise<void> {
		if (!sent || busy || !canResend || !active || document.hidden) return;

		const draft = sent;
		await report(() => sendMemberPost(actor, draft), draft.selection);
	}

	function forget(): void {
		if (busy) return;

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

{#if draftText}
	<section class="compose-section" aria-labelledby="recovery-title">
		<h2 id="recovery-title">Your draft text</h2>
		<p>{recovery ? 'Copy this text before checking access again. ' : ''}It’s only in this tab.</p>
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
{#if canWrite || attempt}
	<section aria-labelledby="private-composer" class="compose-section" aria-busy={busy}>
		<h2 id="private-composer">{canWrite ? 'Write a post' : 'Your last post'}</h2>
		{#if canWrite && attempt === null}
			<form method="post" class="m-composer__root" onsubmit={post}>
				<div class="m-composer__head composer-head">
					<label class="m-field__label" for="member-post-register">Posting as</label>
					<select id="member-post-register" class="m-field__control" bind:value={register}>
						<option value="in-character">In character</option>
						<option value="out-of-character">Out of character</option>
					</select>
					{#if register === 'in-character' && roles.length === 1}
						<strong><bdi>{roles[0].name}</bdi></strong>
					{:else if register === 'in-character' && roles.length}
						<label class="m-field__label" for="member-post-character">Character</label>
						<select
							id="member-post-character"
							class="m-field__control"
							bind:value={character}
							autocomplete="off"
							required
						>
							<option value="">Choose a character</option>
							{#each roles as role (role.id)}
								<option value={role.id}>{role.name}</option>
							{/each}
						</select>
					{/if}
					<span class="m-meta"
						><span class="m-icon" aria-hidden="true">lock</span>Members with scene access</span
					>
				</div>
				<label class="m-visually-hidden" for="member-post-body">Write a post</label>
				<textarea
					id="member-post-body"
					class="m-composer__editor"
					bind:this={editor}
					bind:value={body}
					lang={prefs.writingLanguage || undefined}
					style:font-family={prefs.current.mono ? 'var(--font-mono)' : undefined}
					spellcheck="false"
					rows="8"
					maxlength="65536"
					required
					autocomplete="off"
					onkeydown={composerKeydown}
					aria-describedby="private-draft-note"></textarea>
				<RollPicker bind:roll disabled={busy} />
				<div class="m-composer__foot composer-foot">
					{#if prefs.current.words}<WordCount {body} language={prefs.writingLanguage} />{/if}
					<p class="m-field__help" id="private-draft-note">
						Draft not saved · Ctrl/⌘ + Enter to post
					</p>
					<button class="m-button m-button--variant_filled" type="submit" disabled={busy}
						>Post</button
					>
				</div>
			</form>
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
		{#if issue}<p role="alert" class="issue">{issue}</p>{/if}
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
						disabled={busy}>Send the same draft again</button
					>
				{/if}
				{#if published && selection && sentSelection === selection && onrefresh}
					<button
						class="m-button m-button--variant_outline"
						type="button"
						onclick={onrefresh}
						disabled={busy}>Refresh scene</button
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
	.composer-head,
	.composer-foot {
		flex-wrap: wrap;
		gap: 8px;
		padding: 10px 14px;
	}
	.composer-head strong {
		overflow-wrap: anywhere;
	}
	.composer-head > select {
		width: auto;
		max-width: 100%;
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
