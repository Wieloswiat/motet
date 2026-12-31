<script lang="ts">
	import {
		at_motet_pilot_posthistory as history,
		type at_motet_pilot_querydefs as defs
	} from '@motet/lexicons';
	import { flushSync } from 'svelte';
	import { procedure, XrpcError } from '#lib/api.js';
	import { onAccountLeave, onSafetyChange } from '#lib/inbox/resource.svelte.js';
	import { recordObject } from '#lib/moderation/reading.js';
	import { decodePost, type PostView } from '../records.js';
	import { validReply } from './public-draft.js';
	import { inScene, pin, predecessor, samePin, sameReader, type Source } from './post-version.js';

	let {
		source,
		body,
		readable
	}: {
		source: Source;
		body: string;
		readable: (post: defs.AdmittedPost, content: PostView) => boolean;
	} = $props();

	const post = $derived(source.post);

	const reply = $derived(
		recordObject(post.value) && 'reply' in post.value && validReply(post.value.reply)
			? post.value.reply
			: undefined
	);

	type Mode = 'earlier' | 'reply';

	let mode = $state<Mode>();

	let version = $state.raw<{
		place: defs.Place;
		body: string;
		before?: defs.StrongRef;
		expected?: defs.StrongRef;
	}>();

	let pending = $state.raw<AbortController>();
	const title = $derived(mode === 'reply' ? 'Version replied to' : 'Earlier versions');

	function close() {
		pending?.abort();
		pending = undefined;
		version = undefined;
		mode = undefined;
	}

	function show(node: HTMLDialogElement) {
		node.showModal();
		const leave = onAccountLeave(close);
		const safety = onSafetyChange(close);

		const hide = () => {
			if (document.hidden) flushSync(close);
		};

		document.addEventListener('visibilitychange', hide);
		window.addEventListener('motet:changing-account', close);

		return () => {
			document.removeEventListener('visibilitychange', hide);
			window.removeEventListener('motet:changing-account', close);
			safety();
			leave();
		};
	}

	async function load(choice: Mode, before?: defs.StrongRef) {
		if (document.hidden || pending) return;
		const { actor, world, scene } = source;
		const controller = new AbortController();
		const signal = AbortSignal.any([controller.signal, AbortSignal.timeout(15_000)]);
		const expected = before ? version?.expected : predecessor(post, world);
		pending = controller;
		mode = choice;
		version = undefined;

		try {
			const result = await procedure<history.PostHistoryInput, history.PostHistoryOutput>(
				history.PostHistoryNsid,
				{ actor, world, scene, admission: pin(post.admission), mode: choice, before },
				signal,
				actor
			);

			if (signal.aborted || document.hidden) return;
			const previous = result.post;
			const content = decodePost(previous);

			if (
				!content ||
				!inScene(previous, world, scene) ||
				samePin(previous.admission, post.admission) ||
				!readable(previous, content)
			)
				return;

			if (choice === 'reply') {
				if (!reply || !samePin(previous, reply) || result.before) return;
			} else if (
				previous.author !== post.author ||
				previous.uri !== post.uri ||
				previous.place.epoch !== post.place.epoch ||
				previous.place.seq !== post.place.seq ||
				(expected && !samePin(previous.admission, expected)) ||
				(before && samePin(previous.admission, before)) ||
				(result.before && !samePin(result.before, previous.admission))
			)
				return;

			if (!(await sameReader(source, signal)) || signal.aborted || document.hidden) return;

			version = {
				place: previous.place,
				body: content.body,
				before: result.before && pin(result.before),
				expected: predecessor(previous, world) ?? undefined
			};
		} catch (error) {
			if (!controller.signal.aborted && error instanceof XrpcError && error.status === 401)
				window.dispatchEvent(new Event('motet:stale-account'));
		} finally {
			if (!controller.signal.aborted) pending = undefined;
		}
	}
</script>

{#if reply}
	<button
		class="m-button m-button--variant_text m-button--size_sm"
		type="button"
		onclick={() => load('reply')}
	>
		<span class="m-icon" aria-hidden="true">reply</span>Version replied to
	</button>
{/if}
<button
	class="m-button m-button--variant_text m-button--size_sm"
	type="button"
	onclick={() => load('earlier')}
>
	<span class="m-icon" aria-hidden="true">history</span>Earlier versions
</button>
{#if mode}
	<dialog class="m-dialog__root" aria-label={title} {@attach show} onclose={close}>
		<h2 class="m-dialog__title">{title}</h2>
		{#if pending}<p role="status">Checking version…</p>
		{:else if version}
			<div class="comparison">
				<section>
					<h3>{mode === 'reply' ? 'Answered' : 'Earlier'} · Place {version.place.seq + 1}</h3>
					<p dir="auto">{version.body}</p>
				</section>
				<section>
					<h3>{mode === 'reply' ? 'Reply' : 'On this page'} · Place {post.place.seq + 1}</h3>
					<p dir="auto">{body}</p>
				</section>
			</div>
		{:else}<p role="status">Version unavailable</p>{/if}
		<div class="m-dialog__actions">
			{#if version?.before}
				<button
					class="m-button m-button--variant_outline"
					type="button"
					onclick={() => load('earlier', version?.before)}>One version earlier</button
				>
			{/if}
			<button
				class="m-button m-button--variant_text"
				type="button"
				onclick={(event) => event.currentTarget.closest('dialog')?.close()}>Close</button
			>
		</div>
	</dialog>
{/if}

<style>
	dialog {
		margin: auto;
		width: min(52rem, calc(100vw - 32px));
	}
	.comparison {
		display: grid;
		grid-template-columns: repeat(auto-fit, minmax(min(100%, 19rem), 1fr));
		gap: 16px;
		margin-top: 16px;
	}
	section {
		border-block-start: 1px solid var(--line);
		padding-block-start: 12px;
	}
	h3 {
		font: 600 14px/1.5 var(--font-ui);
		color: var(--ink-muted);
	}
	p {
		margin-top: 8px;
		white-space: pre-wrap;
		overflow-wrap: anywhere;
	}
</style>
