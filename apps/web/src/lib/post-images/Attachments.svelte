<script lang="ts">
	import { flushSync, onMount, tick } from 'svelte';
	import type { at_motet_pilot_createpost as create } from '@motet/lexicons';
	import { subscribeAccounts } from '#lib/components/accounts.js';
	import { onSafetyChange } from '#lib/inbox/resource.svelte.js';
	import { clearOnLeave } from '#lib/moderation/api.js';
	import { descriptionIssue, makeImage, maxImages } from './images.js';

	let {
		author,
		world,
		scene,
		disabled,
		images = $bindable(),
		busy = $bindable(false)
	}: {
		author: string;
		world: string;
		scene: string;
		disabled: boolean;
		images?: create.CreatePostInput['images'];
		busy?: boolean;
	} = $props();

	let input = $state<HTMLInputElement>();
	let panel: HTMLDivElement;
	const id = $props.id();
	let pending = $state.raw<AbortController>();
	let picking = false;
	let suspended = $state(false);
	let inactive = $state(false);
	let issue = $state('');
	const destination = $derived({ author, world, scene });
	const locked = $derived(disabled || inactive || !!pending);
	const full = $derived(images?.length === maxImages);

	$effect(() => {
		const blocked = !!pending || suspended || !!images?.some(({ alt }) => descriptionIssue(alt));

		if (busy !== blocked) busy = blocked;
	});

	function cancel() {
		pending?.abort();
		pending = undefined;
	}

	function clear() {
		if (input) input.value = '';
		picking = false;
		suspended = false;
		images = undefined;
		busy = false;
		issue = '';
		cancel();
	}

	$effect(() => {
		void destination;

		return clear;
	});

	clearOnLeave(() => {
		inactive = true;
		clear();
	});

	function discard() {
		const hadImages = !!images?.length || pending;
		clear();

		if (hadImages) issue = 'Images cleared. Attach them again before posting.';
	}

	function hide() {
		if (!document.hidden) return;

		// A phone can hide the browser to pick another photo. Conceal earlier photos
		// until AccountGuard confirms the same author on return.
		if (picking) suspended = true;
		else discard();
	}

	onMount(() => {
		const safety = onSafetyChange(discard);

		const unsubscribe = subscribeAccounts(([current]) => {
			if (current?.did !== author) {
				inactive = true;
				clear();
			} else if (suspended && !document.hidden) {
				suspended = false;

				if (input?.files?.length) void choose(input);
			}
		});

		return () => {
			safety();
			unsubscribe();
		};
	});

	async function focus(index: number) {
		await tick();
		const field = panel?.querySelectorAll('textarea')[index];

		if (field) field.focus();
		else input?.focus();
	}

	async function choose(field: HTMLInputElement) {
		if (field !== input || suspended) return;
		picking = false;
		const selected = field.files;
		const previous = images ?? [];

		if (!selected?.length || locked || document.hidden) {
			field.value = '';

			return;
		}

		if (selected.length + previous.length > maxImages) {
			field.value = '';
			issue = 'Attach up to four images per post.';

			return;
		}

		const files = Array.from(selected);
		field.value = '';
		issue = '';
		pending = new AbortController();
		const { signal } = pending;

		try {
			// Decode one file at a time, and attach the complete selection or none of it.
			const added = [];

			for (const file of files) {
				const jpeg = await makeImage(file, signal);

				if (signal.aborted) return;
				added.push({ jpeg, alt: '' });
			}

			if (disabled || document.hidden) return;
			images = [...previous, ...added];
			void focus(previous.length);
		} catch {
			if (!signal.aborted)
				issue =
					'Could not add these images. Choose JPEG or PNG files up to 10 MB, 16 megapixels and 8,192 pixels per side.';
		} finally {
			if (!signal.aborted) pending = undefined;
		}
	}

	function remove(index: number) {
		if (!images || locked) return;
		images = images.length === 1 ? undefined : images.toSpliced(index, 1);
		issue = '';
		void focus(Math.min(index, (images?.length ?? 0) - 1));
	}
</script>

<svelte:document onvisibilitychange={() => flushSync(hide)} />

<div class="attachments" bind:this={panel}>
	<div class="actions">
		{#key destination}
			<label class="m-button m-button--variant_text m-button--size_sm">
				<input
					type="file"
					accept="image/jpeg,image/png"
					multiple
					aria-label="Attach images"
					class="m-visually-hidden"
					autocomplete="off"
					bind:this={input}
					disabled={locked || full}
					onclick={() => (picking = true)}
					oncancel={() => (picking = false)}
					onchange={(event) => choose(event.currentTarget)}
				/>
				<span class="m-icon" aria-hidden="true">add_photo_alternate</span>
				Attach images
			</label>
		{/key}
		{#if pending}
			<span role="status">Preparing…</span>
			<button
				type="button"
				class="m-button m-button--variant_text m-button--size_sm"
				onclick={() => {
					cancel();
					void focus(-1);
				}}>Cancel</button
			>
		{:else if suspended}
			<span role="status">Checking account…</span>
		{:else}
			<span class="m-field__help">{images?.length ?? 0} of {maxImages} · JPEG or PNG</span>
		{/if}
	</div>
	{#if issue}<p role="alert" class="m-field__help">{issue}</p>{/if}
	{#if images && !suspended}
		<p class="m-field__help">
			Posting makes these images and descriptions public, even if the World refuses the post. Others
			can keep copies. Drafts don’t save images. Leaving this tab clears them.
		</p>
		{#each images as { jpeg, alt }, index (index)}
			{@const warning = descriptionIssue(alt)}
			<div class="attachment">
				<img
					src={`data:image/jpeg;base64,${jpeg}`}
					alt={`Preview ${index + 1}`}
					draggable="false"
				/>
				<label class="m-textarea__root">
					<span class="m-field__label">Describe image {index + 1}</span>
					<textarea
						class="m-textarea__control"
						style="--rows:2"
						aria-label={`Describe image ${index + 1}`}
						aria-describedby={warning ? `${id}-warning-${index}` : undefined}
						autocomplete="off"
						required
						rows="2"
						maxlength="2000"
						value={alt}
						disabled={locked}
						dir="auto"
						aria-invalid={!!warning}
						oninput={(event) =>
							(images = images?.with(index, { jpeg, alt: event.currentTarget.value }))}></textarea>
					{#if warning}<span id="{id}-warning-{index}" class="m-field__help">{warning}</span>{/if}
				</label>
				<button
					type="button"
					class="m-icon-button m-icon-button--variant_standard"
					aria-label={`Remove image ${index + 1}`}
					title="Remove image"
					disabled={locked}
					onclick={() => remove(index)}><span class="m-icon" aria-hidden="true">close</span></button
				>
			</div>
		{/each}
	{/if}
</div>

<style>
	.attachments {
		padding-inline: 14px;
	}
	.actions {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 8px;
		font: var(--text-ui-meta);
	}
	label:has(input:focus-visible) {
		outline: 2px solid var(--accent-ink);
		outline-offset: 2px;
	}
	label:has(input:disabled) {
		opacity: 0.6;
		cursor: not-allowed;
	}
	.attachment {
		display: grid;
		grid-template-columns: min(22%, 100px) minmax(0, 1fr) auto;
		gap: 8px;
		align-items: start;
		margin-block: 12px;
	}
	.attachment label {
		display: grid;
		gap: 4px;
	}
	img {
		width: 100%;
		aspect-ratio: 1;
		object-fit: contain;
		background: var(--surface-quiet);
		border-radius: var(--radius-md);
	}
	button,
	.actions label {
		min-width: 44px;
		min-height: 44px;
	}
	textarea {
		min-width: 0;
		width: 100%;
		resize: vertical;
		font: 400 16px/1.35 var(--font-ui);
	}
</style>
