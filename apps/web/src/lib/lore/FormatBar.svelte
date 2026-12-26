<script lang="ts">
	import type { at_motet_pilot_loredefs as lore } from '@motet/lexicons';
	import { tick } from 'svelte';
	import ReferencePicker from '#lib/links/ReferencePicker.svelte';
	import { insertionIssue, reference } from '#lib/links/inline.js';
	import type { LinkTarget } from '#lib/links/targets.js';
	import { localPreferences } from '#lib/motet/local-preferences.svelte.js';
	import { byteLength } from '#lib/text.js';
	import { article, insideSpoiler, visibleText } from './article.js';
	import { format, tools, type Tool } from './Format.js';

	let {
		world,
		pages,
		excludePage,
		body = $bindable(),
		selection = $bindable(),
		disabled,
		onchange
	}: {
		world: string;
		pages: lore.Summary[];
		excludePage?: string;
		body: string;
		selection?: {
			start: number;
			end: number;
			direction?: HTMLTextAreaElement['selectionDirection'];
		};
		disabled: boolean;
		onchange: () => void;
	} = $props();

	const prefs = localPreferences();
	let editor: HTMLTextAreaElement;
	let issue = $state('');
	const bytes = $derived(byteLength(body));

	export function focus() {
		editor?.focus();
	}

	function range() {
		return {
			start: editor.selectionStart,
			end: editor.selectionEnd,
			direction: editor.selectionDirection
		};
	}

	function spoilerText(source: string) {
		return article(source)
			.filter((block) => block.kind === 'spoiler')
			.map((block) => block.text);
	}

	function apply(tool: Tool | 'Insert link', link?: string) {
		if (disabled) return;
		const { start, end } = selection ?? range();
		const text = editor.value;
		const change = format(text, start, end, tool, link);

		if ('issue' in change) return cancel(change.issue);
		const { from, to } = change;
		const next = text.slice(0, from) + change.text + text.slice(to);

		if (byteLength(next) > 16384)
			return cancel('Not enough room for formatting. Your text is unchanged.');

		if (tool === 'Insert link') {
			// Spoilers render inline links but never contribute to public page relationships.
			const blocks = insideSpoiler(text, from) ? spoilerText : visibleText;
			const problem = insertionIssue(blocks(text), blocks(next), change.text, true);

			if (problem) return cancel(problem);
		}

		issue = '';
		selection = undefined;
		editor.setRangeText(change.text, from, to);
		body = editor.value;
		onchange();
		editor.setSelectionRange(from + change.start, from + change.end);
		void tick().then(focus);
	}

	function open() {
		if (selection || disabled) return;
		issue = '';
		selection = range();
	}

	function cancel(message = '') {
		issue = message;

		if (!selection) return;
		editor.setSelectionRange(selection.start, selection.end, selection.direction);
		selection = undefined;
		void tick().then(focus);
	}

	function insert(target: LinkTarget, label: string) {
		if (!selection || disabled) return;
		const { start, end } = selection;
		const words = editor.value.slice(start, end).replace(/\n$/, '');
		const link = reference(words || label, target);

		if (!link) return cancel('Choose a short link label on one line.');

		apply('Insert link', link);
	}

	function shortcut(event: KeyboardEvent) {
		if (event.isComposing || event.altKey || !(event.metaKey || event.ctrlKey)) return;
		const key = event.key.toLowerCase();

		if (key !== 'b' && key !== 'i' && key !== 'k') return;
		event.preventDefault();

		if (event.repeat || selection) return;

		if (key === 'k') open();
		else apply(key === 'b' ? 'Bold' : 'Italic');
	}
</script>

<div class="m-textarea__root">
	<div class="heading">
		<span class="m-field__label">Page text</span>
		<span class="m-meta" class:over={bytes > 16384}>{bytes} / 16,384 bytes</span>
	</div>
	<div class="m-composer__tools" role="group" aria-label="Formatting">
		{#each tools as tool (tool.label)}
			<button
				type="button"
				class="m-icon-button m-icon-button--variant_standard m-icon-button--size_sm"
				title={tool.label}
				aria-label={tool.label}
				disabled={!!selection}
				onclick={() => apply(tool.label)}
			>
				<span class="m-icon" aria-hidden="true">{tool.icon}</span>
			</button>
		{/each}
		<button
			type="button"
			class="m-button m-button--variant_text m-button--size_sm"
			aria-expanded={!!selection}
			onclick={() => (selection ? cancel() : open())}
		>
			<span class="m-icon" aria-hidden="true">link</span>Insert link
		</button>
	</div>
	{#if selection}
		<ReferencePicker
			{world}
			{pages}
			{excludePage}
			initial="lore"
			onpick={insert}
			oncancel={() => cancel()}
		/>
	{/if}
	{#if issue}<span role="alert">{issue}</span>{/if}
	<textarea
		class="m-textarea__control m-textarea__control--face_reading"
		aria-label="Page text"
		rows="12"
		maxlength="16384"
		style="--rows:12"
		bind:this={editor}
		bind:value={body}
		readonly={!!selection}
		oninput={() => (issue = '')}
		onkeydown={shortcut}
		lang={prefs.writingLanguage}
		spellcheck={prefs.current.spellcheck}
		placeholder="Leave blank for a stub"></textarea>
</div>

<style>
	.heading {
		display: flex;
		justify-content: space-between;
		align-items: baseline;
		flex-wrap: wrap;
		gap: 4px;
	}
	.m-composer__tools {
		flex-wrap: wrap;
	}
	.over,
	[role='alert'] {
		color: var(--danger-ink);
	}
</style>
