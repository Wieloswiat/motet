<script lang="ts">
	import {
		at_motet_pilot_deletepost as deletion,
		type at_motet_pilot_querydefs
	} from '@motet/lexicons';
	import { procedure, XrpcError } from '#lib/api.js';

	let { post }: { post: at_motet_pilot_querydefs.AdmittedPost } = $props();
	const id = $props.id();
	let dialog = $state<HTMLDialogElement>();
	let pending = $state(false);
	let absent = $state(false);
	let issue = $state('');

	async function remove(): Promise<void> {
		dialog?.close();

		if (pending || absent) return;
		const { uri, cid } = post;
		pending = true;
		issue = '';

		try {
			const result = await procedure<deletion.DeletePostInput, deletion.DeletePostOutput>(
				deletion.DeletePostNsid,
				{ uri, cid },
				AbortSignal.timeout(30_000)
			);

			if (result.uri !== uri || result.cid !== cid) throw new Error('Unexpected deletion receipt.');
			absent = true;
		} catch (cause) {
			if (cause instanceof XrpcError && cause.error === 'PostConflict') {
				issue = 'Your account host has a different version. Reload to check the scene.';
			} else if (cause instanceof XrpcError && cause.status === 401) {
				issue = 'Check that you’re still signed in as the author.';
			} else {
				issue = 'Could not confirm deletion. Check the scene again before retrying.';
			}
		} finally {
			pending = false;
		}
	}
</script>

{#if absent}
	<p class="m-field__help" role="status">
		Your account host no longer has this post. It may still appear here until Motet updates. Reload
		to check.
	</p>
{:else}
	<button
		class="m-button m-button--variant_text m-button--size_sm"
		type="button"
		disabled={pending}
		onclick={() => dialog?.showModal()}
	>
		<span class="m-icon" aria-hidden="true">delete</span>
		{pending ? 'Deleting…' : 'Delete post'}
	</button>
	<dialog
		class="m-dialog__root"
		bind:this={dialog}
		aria-labelledby="{id}-title"
		aria-describedby="{id}-consequences"
	>
		<h2 class="m-dialog__title" id="{id}-title">
			Delete your public post at place {post.place.seq + 1}?
		</h2>
		<p class="m-dialog__body" id="{id}-consequences">
			This deletes the post from your account and hides all versions on Motet. Public copies may
			remain.
		</p>
		<div class="m-dialog__actions">
			<button class="m-button m-button--variant_text" type="button" onclick={() => dialog?.close()}
				>Cancel</button
			>
			<button
				class="m-button m-button--variant_filled m-button--tone_danger"
				type="button"
				onclick={remove}>Delete post</button
			>
		</div>
	</dialog>
	{#if issue}<p role="alert">{issue}</p>{/if}
{/if}

<style>
	dialog {
		margin: auto;
	}
	dialog p {
		margin-block-start: 8px;
	}
	[role='alert'] {
		color: var(--danger-ink);
		font: 14px/1.5 var(--font-ui);
	}
</style>
