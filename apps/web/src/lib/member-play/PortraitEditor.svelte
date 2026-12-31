<script lang="ts">
	import { getAbortSignal, tick } from 'svelte';
	import { makeImage } from '#lib/post-images/images.js';
	import { portraitIssue, type Portrait } from './characters.js';
	import MemberPortrait from './MemberPortrait.svelte';

	let {
		portrait = $bindable(),
		original,
		paused,
		locked
	}: {
		portrait?: Portrait;
		original?: Portrait;
		paused: boolean;
		locked: boolean;
	} = $props();

	const id = $props.id();
	let picker: HTMLInputElement;
	let description = $state<HTMLTextAreaElement>();
	let file = $state.raw<File>();
	let issue = $state('');
	const warning = $derived(portrait && portraitIssue(portrait.alt));
	const disabled = $derived(locked || !!file);

	export function preparing() {
		return !paused && !locked && !!file;
	}

	// A phone can hide the browser to pick a file. Keep the picker mounted,
	// but do not process its result until the fresh membership check passes.
	$effect(() => {
		if (paused || !file) return;

		if (locked) file = undefined;
		else void prepare(file, getAbortSignal());
	});

	async function prepare(image: File, signal: AbortSignal) {
		issue = '';

		try {
			const jpeg = await makeImage(image, signal, 'portrait');

			if (signal.aborted || document.hidden) return;
			portrait = { jpeg, alt: '' };
			void tick().then(() => description?.focus());
		} catch {
			if (!signal.aborted)
				issue = 'Choose a JPEG or PNG up to 10 MB, 16 megapixels and 8,192 pixels per side.';
		} finally {
			if (!signal.aborted) file = undefined;
		}
	}

	function choose() {
		if (!disabled) file = picker.files?.[0];
		picker.value = '';
	}
</script>

<input
	bind:this={picker}
	type="file"
	hidden
	aria-label="Portrait"
	autocomplete="off"
	accept="image/jpeg,image/png"
	onchange={choose}
/>
{#if !paused}
	<div class="portrait">
		{#if portrait}
			<div class="preview"><MemberPortrait {portrait} /></div>
		{/if}
		<div class="controls">
			<div class="actions">
				<button
					class="m-button m-button--variant_outline m-button--size_sm"
					type="button"
					{disabled}
					onclick={() => picker.click()}
				>
					<span class="m-icon" aria-hidden="true">add_photo_alternate</span>
					{portrait ? 'Change portrait' : 'Add portrait'}
				</button>
				{#if portrait}
					<button
						type="button"
						class="m-button m-button--variant_text m-button--size_sm"
						{disabled}
						onclick={() => {
							portrait = undefined;
							issue = '';
						}}>Remove portrait</button
					>
				{/if}
				{#if original && portrait !== original}
					<button
						type="button"
						class="m-button m-button--variant_text m-button--size_sm"
						{disabled}
						onclick={() => {
							portrait = original;
							issue = '';
						}}>Restore portrait</button
					>
				{/if}
			</div>
			{#if file}
				<span role="status">Preparing portrait…</span>
			{:else if issue}
				<span role="alert">{issue}</span>
			{:else}
				<span class="m-field__help">JPEG or PNG · 3:4 centre crop · World members only</span>
			{/if}
			{#if portrait}
				{@const { jpeg, alt } = portrait}
				<label class="m-field__label" for={id}>Describe this portrait</label>
				<div class="m-textarea__root">
					<textarea
						class="m-textarea__control"
						{id}
						bind:this={description}
						{disabled}
						value={alt}
						rows="2"
						maxlength="480"
						autocomplete="off"
						spellcheck="false"
						dir="auto"
						required
						aria-invalid={!!warning}
						aria-describedby={warning ? `${id}-warning` : undefined}
						oninput={(event) => (portrait = { jpeg, alt: event.currentTarget.value })}></textarea>
				</div>
				{#if warning}<span class="m-field__help" id="{id}-warning">{warning}</span>{/if}
			{/if}
		</div>
	</div>
{/if}

<style>
	.portrait,
	.actions {
		display: flex;
		align-items: start;
		flex-wrap: wrap;
		gap: 8px;
	}
	.portrait {
		gap: 16px;
	}
	.preview {
		width: min(32%, 132px);
		aspect-ratio: 3/4;
		border-radius: var(--radius-md);
		overflow: hidden;
	}
	.controls {
		flex: 1 1 240px;
		min-width: 0;
		display: grid;
		gap: 8px;
	}
	[role='alert'] {
		color: var(--danger-ink);
	}
</style>
