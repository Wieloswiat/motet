<script lang="ts">
	import { onDestroy } from 'svelte';
	import {
		at_motet_pilot_createpost as posts,
		at_motet_pilot_getpoststatus as status,
		at_motet_pilot_post as post
	} from '@motet/lexicons';
	import { procedure, query, XrpcError } from '#lib/api.js';
	import PublicComposer from '../[scene]/PublicComposer.svelte';
	import type { CastCharacter } from '../records.js';
	import type { Destination } from '../[scene]/public-draft.js';

	let {
		world,
		scene,
		author,
		player,
		opening,
		characters,
		archived,
		title
	}: Destination & {
		player: string;
		opening: string;
		characters: CastCharacter[];
		archived: boolean;
		title: string;
	} = $props();

	let attempt = $state.raw<{
		draft: posts.CreatePostInput;
		onadmitted: () => void;
		onunsent: (character?: boolean) => void;
	}>();

	let cid = $state('');
	let queued = $state(false);
	let busy = $state(false);
	let finished = $state(false);
	let message = $state('');
	const controller = new AbortController();
	const { signal } = controller;

	onDestroy(() => controller.abort());

	async function publish(
		draft: posts.CreatePostInput,
		onadmitted: () => void,
		onunsent: (character?: boolean) => void
	) {
		if (
			archived ||
			attempt ||
			draft.author !== author ||
			draft.world !== world ||
			draft.scene !== scene
		)
			return;
		attempt = { draft, onadmitted, onunsent };
		await reconcile('post');
	}

	async function reconcile(action: 'post' | 'retry') {
		if (!attempt || busy || finished || signal.aborted) return;
		const { draft, onadmitted, onunsent } = attempt;
		const uri = `at://${author}/${post.PostNsid}/${draft.op}`;
		busy = true;
		message = cid ? 'Checking admission…' : queued ? 'Checking queued post…' : 'Posting…';

		try {
			// With a receipt, check only the pinned version. Without one, replay the
			// original operation, never a new TID or a second scene creation.
			const result = cid
				? await query<status.GetPostStatusOutput>(
						(input, init) =>
							fetch(input, {
								...init,
								signal: AbortSignal.any([signal, AbortSignal.timeout(8000)])
							}),
						status.GetPostStatusNsid,
						{ uri }
					)
				: await procedure<posts.CreatePostInput, posts.CreatePostOutput>(
						posts.CreatePostNsid,
						draft,
						AbortSignal.any([signal, AbortSignal.timeout(45_000)]),
						author
					);

			if (signal.aborted) return;

			if (result.uri !== uri || !result.cid || (cid && result.cid !== cid))
				throw new Error('Different post');
			cid = result.cid;

			if (result.status === 'admitted') {
				finished = true;
				message = 'Opening post admitted. It may take a moment to appear.';
				onadmitted();
			} else if (result.status === 'refused' || result.status === 'failed') {
				finished = true;
				message =
					'The scene is open but the post wasn’t admitted. It may still be public on your account.';
			} else {
				message = 'Waiting for admission. Don’t post again.';
			}
		} catch (error) {
			// After a receipt, no status check can release the pinned post.
			const failure = !cid && error instanceof XrpcError ? error : undefined;

			if (failure?.status === 503 && failure.error === 'PublicPostQueued') {
				queued = true;
				message = 'Opening post queued. Motet may retry automatically. Don’t post again.';
			} else if (failure?.status === 409 && failure.error === 'PublicPostingClosed') {
				message = 'Posting is closed. Wait for the World to reopen before retrying this post.';
			} else if (
				failure?.status === 409 &&
				['PublicPostNotSent', 'CharacterNotSent'].includes(failure.error)
			) {
				// Only a terminal receipt can rule out an earlier send with a lost reply.
				attempt = undefined;
				queued = false;
				message = '';
				onunsent(failure.error === 'CharacterNotSent');
			} else if (
				action === 'post' &&
				((failure?.status === 404 && failure.error === 'NotFound') ||
					(failure?.status === 400 &&
						['InvalidRequest', 'InvalidCharacter'].includes(failure.error)))
			) {
				attempt = undefined;
				message = draft.character
					? 'Post not sent. Check the scene or choose another character.'
					: 'Post not sent. Check the scene and review your post.';
			} else {
				message =
					'Could not confirm admission. Your scene is open and the post may already be public.';
			}
		} finally {
			busy = false;
		}
	}
</script>

<section aria-labelledby="review">
	<h2 id="review">Scene opened: <bdi>{title}</bdi></h2>
	{#if !archived && !attempt}<p>Review your speaker and opening post before publishing.</p>{/if}
	<PublicComposer
		{world}
		{scene}
		{author}
		{player}
		{opening}
		{characters}
		onpost={publish}
		blocked={!!attempt}
		closed={archived || !!attempt}
	/>
	<p role="status">{message}</p>
	{#if attempt && !busy && !finished}
		<button
			class="m-button m-button--variant_outline"
			type="button"
			onclick={() => reconcile('retry')}
		>
			{cid ? 'Check admission' : queued ? 'Check queued post' : 'Retry same post'}
		</button>
	{/if}
</section>

<style>
	h2 {
		font: var(--text-ui-heading);
		margin: 0;
	}
	p {
		margin-block: 12px;
	}
</style>
