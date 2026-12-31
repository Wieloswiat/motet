<script lang="ts">
	import { flushSync, getAbortSignal } from 'svelte';
	import {
		at_motet_pilot_getpostimage as image,
		type at_motet_pilot_querydefs as defs
	} from '@motet/lexicons';
	import { procedure } from '#lib/api.js';
	import { onAccountLeave, onSafetyChange } from '#lib/inbox/resource.svelte.js';
	import { imageBlob, postDescriptions } from './images.js';

	let {
		actor,
		post,
		target
	}: {
		actor: string;
		post: defs.AdmittedPost;
		target: { world: string; scene: string };
	} = $props();

	const descriptions = $derived(postDescriptions(post.value));

	const source = $derived({
		actor,
		world: decodeURIComponent(target.world),
		scene: decodeURIComponent(target.scene),
		admission: { uri: post.admission.uri, cid: post.admission.cid },
		post: { uri: post.uri, cid: post.cid }
	});

	type Choice = { source: typeof source; index: number };

	let choice = $state.raw<Choice>();

	const current = $derived(
		choice?.source === source && descriptions[choice.index] ? choice : undefined
	);

	const open = $derived(!!current);
	let result = $state.raw<{ choice: Choice; url?: string }>();

	function close() {
		choice = undefined;
	}

	function show(index: number) {
		if (actor && !document.hidden && descriptions[index]) choice = { source, index };
	}

	// Only an open gallery needs listeners. Returning to the page never refetches an image.
	$effect(() => {
		if (!open) return;
		const leave = onAccountLeave(close);
		const safety = onSafetyChange(close);

		const hide = () => {
			if (document.hidden) flushSync(close);
		};

		document.addEventListener('visibilitychange', hide);

		return () => {
			document.removeEventListener('visibilitychange', hide);
			safety();
			leave();
		};
	});

	$effect(() => {
		const request = current;

		if (!request) return;
		const signal = getAbortSignal();
		let url: string | undefined;

		void procedure<image.GetPostImageInput, image.GetPostImageOutput>(
			image.GetPostImageNsid,
			{ ...request.source, index: request.index },
			AbortSignal.any([signal, AbortSignal.timeout(20000)]),
			request.source.actor
		)
			.then(({ jpeg }) => {
				if (signal.aborted || document.hidden || request !== current) return;
				url = URL.createObjectURL(imageBlob(jpeg));
				result = { choice: request, url };
			})
			.catch(() => {
				if (!signal.aborted && request === current) result = { choice: request };
			});

		return () => {
			if (url) URL.revokeObjectURL(url);
			result = undefined;
		};
	});
</script>

{#if actor && descriptions.length}
	<div class="controls">
		<button
			class="m-button m-button--variant_text m-button--size_sm"
			type="button"
			aria-expanded={open}
			onclick={() => (open ? close() : show(0))}
		>
			<span class="m-icon" aria-hidden="true">photo_library</span>
			{open ? 'Hide' : 'View'}
			{descriptions.length === 1 ? 'image' : `${descriptions.length} images`}
		</button>
		{#if current && descriptions.length > 1}
			{@const index = current.index}
			<div class="controls">
				<button
					class="m-icon-button m-icon-button--variant_standard"
					type="button"
					aria-label="Previous image"
					onclick={() => show((index + descriptions.length - 1) % descriptions.length)}
				>
					<span class="m-icon" aria-hidden="true">chevron_left</span>
				</button>
				<span role="status">{index + 1} of {descriptions.length}</span>
				<button
					class="m-icon-button m-icon-button--variant_standard"
					type="button"
					aria-label="Next image"
					onclick={() => show((index + 1) % descriptions.length)}
				>
					<span class="m-icon" aria-hidden="true">chevron_right</span>
				</button>
			</div>
		{/if}
	</div>
	{#if current}
		{@const active = current}
		{#if result?.choice !== active}
			<p class="m-field__help" role="status">Loading image…</p>
		{:else if result.url}
			<figure>
				<img
					src={result.url}
					alt={descriptions[active.index]}
					draggable="false"
					onerror={() => {
						if (active === current) result = { choice: active };
					}}
				/>
				<figcaption dir="auto" aria-hidden="true">{descriptions[active.index]}</figcaption>
			</figure>
		{:else}
			<p class="m-field__help" role="status">Image unavailable.</p>
		{/if}
	{/if}
{/if}

<style>
	.controls {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 4px;
		font: var(--text-ui-meta);
	}
	button {
		min-width: 44px;
		min-height: 44px;
	}
	figure {
		margin: 0;
		background: var(--surface-quiet);
		border-radius: var(--radius-md);
		overflow: hidden;
	}
	img {
		display: block;
		max-width: 100%;
		max-height: 65dvh;
		object-fit: contain;
		margin: auto;
	}
	figcaption {
		padding: 10px 14px;
		font: var(--text-ui-meta);
		white-space: pre-wrap;
		overflow-wrap: anywhere;
	}
</style>
