<script lang="ts">
	import type { Snippet } from 'svelte';
	import ReferencePicker from '#lib/links/ReferencePicker.svelte';
	import { insertionIssue, reference } from '#lib/links/inline.js';
	import type { LinkTarget } from '#lib/links/targets.js';
	import { byteLength } from '#lib/text.js';

	let {
		label,
		locked,
		world,
		limit,
		validate,
		open = $bindable(),
		children
	}: {
		label: string;
		locked: boolean;
		world?: string;
		limit: number;
		validate?: (value: string) => string;
		open?: string;
		children: Snippet;
	} = $props();

	interface Insertion {
		editor: HTMLTextAreaElement;
		start: number;
		end: number;
		source: string;
	}

	const id = $props.id();
	let field: HTMLDivElement;
	let selection: Insertion;
	let issue = $state('');

	function choose() {
		const editor = field.querySelector('textarea');

		if (!editor || locked) return;
		issue = '';
		selection = {
			editor,
			start: editor.selectionStart,
			end: editor.selectionEnd,
			source: editor.value
		};
		open = id;
	}

	function close() {
		open = undefined;
		selection.editor.focus();
	}

	function insert(target: LinkTarget, title: string) {
		const { editor, source, start, end } = selection;

		if (locked || open !== id || !editor.isConnected) return;
		const link = reference(start === end ? title : source.slice(start, end), target);

		if (source !== editor.value) issue = 'The text changed. Choose the link again.';
		else if (!link)
			issue = 'Select a short name on one line or place the cursor without selecting.';
		else {
			const next = source.slice(0, start) + link + source.slice(end);

			if (byteLength(next) > limit) issue = 'Not enough room for the link. Your text is unchanged.';
			else issue = insertionIssue([source], [next], link, false) || validate?.(next) || '';

			if (!issue) {
				editor.setRangeText(link, start, end, 'end');
				editor.dispatchEvent(new Event('input', { bubbles: true }));
			}
		}

		close();
	}
</script>

<div
	class="field"
	bind:this={field}
	onfocusin={(event) => {
		if (open === id && event.target instanceof HTMLTextAreaElement) open = undefined;
	}}
	oninput={() => (issue = '')}
>
	{@render children()}
	{#if !locked && open === id}
		<ReferencePicker {world} initial="characters" onpick={insert} oncancel={close} />
	{:else}
		<button
			type="button"
			disabled={locked}
			class="m-button m-button--variant_text m-button--size_sm"
			aria-label="Insert link in {label}"
			onclick={choose}><span class="m-icon" aria-hidden="true">link</span>Insert link</button
		>
	{/if}
	{#if issue}<span class="m-field__help" data-tone="danger" role="alert">{issue}</span>{/if}
</div>

<style>
	.field {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: var(--space-1);
	}
	button {
		justify-self: start;
	}
</style>
