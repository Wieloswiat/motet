<script lang="ts">
	import { onAccountLeave } from '#lib/inbox/resource.svelte.js';
	import { notation, notationLimit, parseNotation, rollHelp, type RollRequest } from './dice.js';

	let {
		label,
		current,
		disabled,
		apply
	}: {
		label: string;
		current: RollRequest | null | undefined;
		disabled: boolean;
		apply: (next: RollRequest) => void;
	} = $props();

	const id = $props.id();
	let dialog = $state<HTMLDialogElement>();
	let text = $state<string>();
	let composing = $state(false);
	const preview = $derived(text && !composing ? parseNotation(text) : null);

	function clear() {
		text = undefined;
		composing = false;
	}

	// Keep the surrounding composer inert. A multiline field preserves pasted
	// line breaks so two numbers cannot silently become a different one.
	function show(node: HTMLDialogElement) {
		node.showModal();
		const field = node.querySelector('textarea');
		field?.setAttribute('autocorrect', 'off');
		field?.select();

		return onAccountLeave(clear);
	}

	function accept() {
		if (!preview || disabled || document.hidden || !dialog?.open) return;
		apply(preview);
		dialog.close();
	}

	function edit(event: KeyboardEvent) {
		if (event.key !== 'Enter' || event.isComposing || composing) return;
		event.preventDefault();

		if (!event.repeat) accept();
	}
</script>

<svelte:document
	onvisibilitychange={() => {
		if (document.hidden) clear();
	}}
/>

<button
	class="m-button m-button--variant_text m-button--size_sm"
	type="button"
	{disabled}
	aria-haspopup="dialog"
	onclick={() => (text = current ? notation(current) : '')}>{label}</button
>
{#if text !== undefined && !disabled}
	<dialog
		class="m-dialog__root"
		bind:this={dialog}
		aria-labelledby="{id}-title"
		{@attach show}
		onclose={clear}
	>
		<h2 class="m-dialog__title" id="{id}-title">{label}</h2>
		<div class="m-dialog__body">
			<p id="{id}-help">
				Try 2d6+3, d% or d6 + d6 - 1. Add only dice of the same size. Enter applies. Esc cancels.
			</p>
			<label class="m-field__label" for={id}>Dice notation</label>
			<textarea
				class="m-field__control"
				{id}
				rows="2"
				form=""
				autocomplete="off"
				autocapitalize="none"
				spellcheck="false"
				translate="no"
				aria-describedby="{id}-help {id}-preview"
				aria-invalid={!!text && !composing && !preview}
				bind:value={text}
				onkeydown={edit}
				oncompositionstart={() => (composing = true)}
				oncompositionend={() => (composing = false)}></textarea>
			<p id="{id}-preview" role="status">
				{#if preview}Preview: <strong>{notation(preview)}</strong>
				{:else if text.length > notationLimit}Use at most {notationLimit} characters.
				{:else if !composing}{rollHelp}{/if}
			</p>
		</div>
		<div class="m-dialog__actions">
			<button class="m-button m-button--variant_text" type="button" onclick={() => dialog?.close()}
				>Cancel</button
			>
			<button
				class="m-button m-button--variant_filled"
				type="button"
				disabled={!preview}
				onclick={accept}>Apply dice</button
			>
		</div>
	</dialog>
{/if}

<style>
	dialog {
		margin: auto;
	}
	.m-dialog__body {
		margin-block-start: 8px;
	}
	textarea {
		display: block;
		margin-block: 4px 8px;
	}
</style>
