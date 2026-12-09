<script lang="ts">
	import { onDestroy, onMount, tick } from 'svelte';
	import { XrpcError } from '#lib/api.js';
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
		selection,
		onrefresh
	}: {
		selection: string | null;
		onrefresh?: () => Promise<void>;
	} = $props();

	let attempt = $state<string | null>(null);
	let body = $state('');
	let register = $state<Register>('in-character');
	let sent = $state.raw<PostDraft | null>(null);
	let sentSelection = $state<string | null>(null);
	let progress = $state.raw<AuthorProgress | null>(null);
	let busy = $state(false);
	let issue = $state('');
	let abandon = $state(false);
	let editor = $state<HTMLTextAreaElement | null>(null);
	let active = true;
	let previousSelection: string | null = null;

	const refusal: Record<Refusal, string> = {
		UnknownScene: 'This scene is no longer available.',
		SceneClosed: 'This scene is closed.',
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
		!issue &&
			sent !== null &&
			sent.selection === selection &&
			(progress?.status === 'prepared' || progress?.status === 'writeUnconfirmed')
	);

	onMount(() => {
		attempt = storedPostAttempt();
	});

	onDestroy(() => {
		active = false;
	});

	$effect(() => {
		const target = selection;

		if (target === previousSelection) return;
		previousSelection = target;
		body = '';
		register = 'in-character';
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

	async function report(request: () => Promise<AuthorProgress>): Promise<void> {
		busy = true;
		issue = '';
		abandon = false;

		try {
			const reply = await request();

			if (!active) return;

			if (!validProgress(reply)) throw new Error('Unconfirmed post result');
			progress = reply;

			if (reply.status === 'admitted') {
				body = '';
				sent = null;
			}
		} catch (error) {
			if (!active) return;

			const code = error instanceof XrpcError ? error.error : '';

			if (code === 'ConsentRequired' || code === 'AuthRequired') {
				issue = 'Posting access could not be confirmed. Check your account and scene access.';
			} else if (code === 'NotFound') {
				issue = 'This request could not be found in this session. Its outcome is unknown.';
			} else if (code === 'PrivatePostInUse') {
				issue = 'This post is still being checked. Check its result in a moment.';
			} else {
				issue = 'We couldn’t confirm the result. Check this attempt before posting again.';
			}
		} finally {
			if (active) busy = false;
		}
	}

	async function post(event: SubmitEvent): Promise<void> {
		event.preventDefault();

		if (busy || attempt !== null || !selection) return;

		if (!body.trim()) {
			issue = 'Write something before posting.';

			return;
		}

		if (new TextEncoder().encode(body).length > 65_536) {
			issue = 'This post is too long. Shorten it before posting.';

			return;
		}

		const id = crypto.randomUUID();
		const draft = { attempt: id, selection, body, register };
		attempt = id;
		sent = draft;
		sentSelection = selection;
		storePostAttempt(id);
		await report(() => sendMemberPost(draft));
	}

	async function check(action: 'status' | 'retry'): Promise<void> {
		if (!attempt || busy || (action === 'retry' && !canRetry)) return;

		const id = attempt;
		await report(() => checkMemberPost(action, id));
	}

	async function resend(): Promise<void> {
		if (!sent || busy || !canResend) return;

		const draft = sent;
		await report(() => sendMemberPost(draft));
	}

	function forget(): void {
		if (busy) return;

		attempt = null;
		progress = null;
		sent = null;
		sentSelection = null;
		issue = '';
		abandon = false;
		storePostAttempt(null);
		void tick().then(() => editor?.focus());
	}
</script>

{#if selection || attempt}
	<section aria-labelledby="private-composer" class="compose-section" aria-busy={busy}>
		<h2 id="private-composer">{selection ? 'Write a post' : 'Your last post'}</h2>
		{#if selection && attempt === null}
			<form method="post" class="m-composer__root" onsubmit={post}>
				<div class="m-composer__head composer-head">
					<label class="m-field__label" for="member-post-register">Posting as</label>
					<select id="member-post-register" class="m-field__control" bind:value={register}>
						<option value="in-character">In character</option>
						<option value="out-of-character">Out of character</option>
					</select>
					<span class="m-field__help">Audience: Members with scene access</span>
				</div>
				<label class="m-visually-hidden" for="member-post-body">Write a post</label>
				<textarea
					id="member-post-body"
					class="m-composer__editor"
					bind:this={editor}
					bind:value={body}
					rows="8"
					maxlength="65536"
					required
					autocomplete="off"
					aria-describedby="private-draft-note"></textarea>
				<div class="m-composer__foot composer-foot">
					<p class="m-field__help" id="private-draft-note">
						Draft not saved. Keep this tab open while writing.
					</p>
					<button class="m-button m-button--variant_filled" type="submit" disabled={busy}
						>Post</button
					>
				</div>
			</form>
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
						disabled={busy}>Dismiss post result</button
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
	.composer-head > select {
		width: auto;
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
