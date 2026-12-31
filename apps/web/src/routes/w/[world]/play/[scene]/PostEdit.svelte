<script lang="ts">
	import { guardProse } from '#lib/member-play/leave.js';
	import { at_motet_pilot_editpost as edits } from '@motet/lexicons';
	import { flushSync, onMount, untrack } from 'svelte';
	import { procedure, XrpcError } from '#lib/api.js';
	import { onSafetyChange } from '#lib/inbox/resource.svelte.js';
	import { clearOnLeave } from '#lib/moderation/api.js';
	import { byteLength } from '#lib/text.js';
	import { nextTid } from '#lib/tid.js';
	import { validReply } from './public-draft.js';
	import { canResume, pin, type Source } from './post-version.js';

	let { source, original, dismiss }: { source: Source; original: string; dismiss: () => void } =
		$props();

	const id = $props.id();
	let open = $state(false);
	let draft = $state<string>(untrack(() => original));
	let operation = $state.raw<edits.EditPostInput>();
	let pending = $state.raw<AbortController>();
	let publishedCid: string | undefined;
	let outcome = $state('');
	let issue = $state('');
	const changed = $derived(!outcome && draft !== original);
	const tooLong = $derived(!!draft && (draft.length > 65536 || byteLength(draft) > 65536));
	const account = clearOnLeave(() => finish('Reload to check your account.'));

	const confirmDiscard = guardProse(() => changed || !!operation);

	onMount(() => {
		const safety = onSafetyChange(() => finish('Reload to check your safety settings.'));
		window.addEventListener('motet:changing-account', () => flushSync(conceal), {
			signal: account
		});
		window.addEventListener('motet:changing-lanes', checkLaneChange, { signal: account });
		void resume();

		return () => {
			safety();
			pending?.abort();
			dismiss();
		};
	});

	function checkLaneChange(event: Event) {
		if (event.defaultPrevented || (!changed && !operation)) return;

		const warning = operation
			? 'This edit may already be public. Changing the view may discard your chance to retry it. Continue?'
			: 'Changing the view may discard your unsaved edit. Continue?';

		if (!window.confirm(warning)) event.preventDefault();
	}

	function conceal() {
		pending?.abort();
		pending = undefined;
		open = false;
		issue = '';
	}

	function finish(message: string) {
		conceal();
		draft = '';
		operation = undefined;
		publishedCid = undefined;
		outcome = message;
	}

	function denied(error: XrpcError) {
		if (error.status === 401) window.dispatchEvent(new Event('motet:stale-account'));

		return (
			[401, 403, 404].includes(error.status) ||
			[
				'EditUnavailable',
				'PublicPostingClosed',
				'PublicPostNotSent',
				'InvalidCharacter',
				'CharacterNotSent'
			].includes(error.error)
		);
	}

	async function resume() {
		if (pending || account.aborted || document.hidden || outcome) return;

		const request = new AbortController();
		pending = request;
		issue = '';

		try {
			const allowed = await canResume(
				source,
				AbortSignal.any([request.signal, AbortSignal.timeout(15_000)])
			);

			if (request.signal.aborted || document.hidden) return;

			if (allowed) open = true;
			else
				finish(
					operation
						? 'Your edit may already be public. Check the scene and your account before trying again.'
						: 'This version can no longer be edited. Check the scene before trying again.'
				);
		} catch (error) {
			if (request.signal.aborted) return;

			if (error instanceof XrpcError && denied(error)) finish('This edit is no longer available.');
			else
				issue = changed
					? 'Could not check the scene. Your edit stays in this tab.'
					: 'Could not check the scene. Try again.';
		} finally {
			if (!request.signal.aborted) pending = undefined;
		}
	}

	async function submit() {
		if (
			!open ||
			pending ||
			account.aborted ||
			document.hidden ||
			!changed ||
			tooLong ||
			!draft.trim()
		)
			return;
		const { actor, world, scene, post } = source;
		const request = new AbortController();
		pending = request;
		issue = '';
		operation ??= {
			actor,
			world,
			scene,
			post: pin(post),
			previousAdmission: pin(post.admission),
			op: nextTid(),
			body: draft
		};

		try {
			const result = await procedure<edits.EditPostInput, edits.EditPostOutput>(
				edits.EditPostNsid,
				operation,
				AbortSignal.any([request.signal, AbortSignal.timeout(30_000)]),
				actor
			);

			if (request.signal.aborted || document.hidden) return;

			if (
				result.uri !== post.uri ||
				!validReply(pin(result)) ||
				result.cid === post.cid ||
				(publishedCid && result.cid !== publishedCid)
			)
				throw new Error('Unexpected edit receipt');

			if (
				result.status === 'admitted' &&
				result.epoch === post.place.epoch &&
				result.seq === post.place.seq
			)
				finish('Edit accepted. Save any drafts before reloading to see the change.');
			else if (result.status === 'failed' || result.status === 'refused')
				finish(
					'The World did not accept the edit. Your account may still show the new text publicly.'
				);
			else if (result.status === 'pending') {
				publishedCid = result.cid;
				issue = 'The World has not confirmed the edit yet.';
			} else throw new Error('Unknown edit status');
		} catch (error) {
			if (request.signal.aborted) return;

			if (error instanceof XrpcError && denied(error))
				finish(
					'Editing is no longer available. Check the scene and your account before trying again.'
				);
			else issue = 'Could not confirm the edit. It may already be public.';
		} finally {
			if (!request.signal.aborted) pending = undefined;
		}
	}

	function cancel(event: Event) {
		event.preventDefault();

		if (pending) return;

		if (operation) conceal();
		else if (confirmDiscard()) dismiss();
	}
</script>

<svelte:document
	onvisibilitychange={() => {
		if (document.hidden && (open || pending)) flushSync(conceal);
	}}
/>

{#if outcome}<p role="status" class="m-field__help">{outcome}</p>
{:else if !open}
	<button
		class="m-button m-button--variant_text m-button--size_sm"
		type="button"
		disabled={!!pending}
		onclick={resume}
	>
		<span class="m-icon" aria-hidden="true">edit</span>Resume edit
	</button>
{/if}
{#if open}
	<dialog
		class="m-dialog__root"
		aria-labelledby="{id}-title"
		{@attach (node) => node.showModal()}
		oncancel={cancel}
	>
		<h2 class="m-dialog__title" id="{id}-title">
			Edit public post · Place {source.post.place.seq + 1}
		</h2>
		<label class="m-textarea__root">
			Post text
			<textarea
				class="m-textarea__control m-textarea__control--face_reading"
				dir="auto"
				autocomplete="off"
				rows="6"
				maxlength="65536"
				readonly={!!operation}
				bind:value={draft}></textarea>
		</label>
		<div class="m-dialog__body">
			<p>
				Only the text changes. Earlier versions stay readable. Your account host can publish the
				edit even if the World refuses it. Public copies cannot be recalled.
			</p>
			{#if tooLong}<p role="alert">Shorten the text to 65,536 bytes or less.</p>{/if}
			{#if issue}<p role="alert">{issue}</p>{/if}
			{#if operation && !pending}<p>
					Retry sends this same edit. Closing keeps it in this tab. Leaving this page discards the
					retry.
				</p>{/if}
		</div>
		<div class="m-dialog__actions">
			<button
				class="m-button m-button--variant_text"
				type="button"
				disabled={!!pending}
				onclick={cancel}>{operation ? 'Close' : 'Cancel'}</button
			>
			<button
				class="m-button m-button--variant_filled"
				type="button"
				disabled={!!pending || !changed || !draft.trim() || tooLong}
				onclick={submit}>{pending ? 'Sending…' : operation ? 'Retry edit' : 'Publish edit'}</button
			>
		</div>
	</dialog>
{:else if issue}<p role="alert" class="m-field__help">{issue}</p>
{:else if pending}<p role="status" class="m-field__help">Checking this version…</p>{/if}

<style>
	dialog {
		margin: auto;
		width: min(40rem, calc(100vw - 32px));
	}
	label {
		margin-block: 16px;
		font: 600 14px/1.5 var(--font-ui);
	}
	textarea {
		font-weight: 400;
	}
</style>
