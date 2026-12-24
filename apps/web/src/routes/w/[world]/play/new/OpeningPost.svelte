<script lang="ts">
	import { onDestroy } from 'svelte';
	import {
		at_motet_pilot_createpost as posts,
		at_motet_pilot_getpoststatus as status,
		at_motet_pilot_post as post
	} from '@motet/lexicons';
	import { procedure, query, XrpcError } from '#lib/api.js';
	import PublicComposer from '../[scene]/PublicComposer.svelte';
	import type { Destination } from '../[scene]/public-draft.js';

	let {
		world,
		scene,
		author,
		player,
		opening,
		title
	}: Destination & {
		player: string;
		opening: string;
		title: string;
	} = $props();

	let attempt = $state.raw<{ draft: posts.CreatePostInput; onadmitted: () => void }>();
	let cid = $state('');
	let busy = $state(false);
	let finished = $state(false);
	let message = $state('');
	const controller = new AbortController();
	const { signal } = controller;

	onDestroy(() => controller.abort());

	async function publish(draft: posts.CreatePostInput, onadmitted: () => void) {
		if (attempt || draft.author !== author || draft.world !== world || draft.scene !== scene)
			return;
		attempt = { draft, onadmitted };
		await reconcile('post');
	}

	async function reconcile(action: 'post' | 'retry') {
		if (!attempt || busy || finished || signal.aborted) return;
		const { draft, onadmitted } = attempt;
		const uri = `at://${author}/${post.PostNsid}/${draft.op}`;
		busy = true;
		message = cid ? 'Checking admission…' : 'Posting…';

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
						AbortSignal.any([signal, AbortSignal.timeout(45_000)])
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
			// A refusal on retry says nothing about a previous send with a lost reply.
			if (
				action === 'post' &&
				error instanceof XrpcError &&
				((error.status === 404 && error.error === 'NotFound') ||
					(error.status === 400 && error.error === 'InvalidRequest'))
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
	{#if !attempt}<p>Review your public opening post as <bdi>{player}</bdi>.</p>{/if}
	<PublicComposer
		{world}
		{scene}
		{author}
		{player}
		{opening}
		onpost={publish}
		blocked={!!attempt}
		closed={!!attempt}
	/>
	<p role="status">{message}</p>
	{#if attempt && !busy && !finished}
		<button
			class="m-button m-button--variant_outline"
			type="button"
			onclick={() => reconcile('retry')}
		>
			{cid ? 'Check admission' : 'Retry same post'}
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
