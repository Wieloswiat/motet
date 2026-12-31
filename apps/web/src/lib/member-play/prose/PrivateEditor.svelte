<script lang="ts">
	import type { Snippet } from 'svelte';
	import { localPreferences } from '#lib/motet/local-preferences.svelte.js';
	import WordCount from '#lib/components/WordCount.svelte';
	import RollPicker from '#lib/components/RollPicker.svelte';
	import { notation, type RollRequest } from '#lib/components/dice.js';
	import { byteLength } from '#lib/text.js';
	import type { MemberRole } from '../characters.js';
	import { composerKeydown } from '../leave.js';
	import type { Register } from '../post.js';
	import PrivateProse from '../PrivateProse.svelte';
	import { displayedProse, quotePrefix } from './format.js';

	let {
		body = $bindable(),
		character = $bindable(),
		register = $bindable(),
		roll = $bindable(),
		issue = $bindable(),
		roles,
		npc,
		requestedRoll,
		writingTools,
		postBlocked,
		onsubmit
	}: {
		body: string;
		character: string;
		register: Register;
		roll: RollRequest | undefined;
		issue: string;
		roles: MemberRole[];
		npc?: string;
		requestedRoll?: RollRequest;
		writingTools: Snippet;
		postBlocked: boolean;
		onsubmit: (event: SubmitEvent) => Promise<void>;
	} = $props();

	const prefs = localPreferences();
	const ooc = $derived(register === 'out-of-character');

	const tools = [
		{ label: 'Bold', icon: 'format_bold', mark: '*' },
		{ label: 'Italic', icon: 'format_italic', mark: '_' },
		{ label: 'Quote selection', icon: 'format_quote', mark: '“' },
		{ label: 'Inline code', icon: 'data_object', mark: '`' }
	];

	let panel: HTMLDialogElement;
	let editor: HTMLTextAreaElement;
	let expanded = $state(false);
	let preview = $state(false);

	export function focus(): void {
		editor.focus();
	}

	export function quote(text: string): void {
		const { selectionStart, selectionEnd, selectionDirection } = editor;
		focus();

		if (document.activeElement !== editor || editor.value !== textareaValue()) {
			issue = 'The editor changed. Check your text and quote again.';

			return;
		}

		const prefix = quotePrefix(text);
		const next = prefix + body;

		// Literal marks from code in the original could format a different phrase here.
		if (!prefix || displayedProse(prefix) !== prefix) {
			issue = 'This quote wouldn’t read the same. Your text is unchanged.';

			return;
		}

		if (byteLength(next) > 65_536) {
			issue = 'Not enough room for the quote. Your text is unchanged.';

			return;
		}

		insertText(prefix, 0, next);
		editor.setSelectionRange(
			selectionStart + prefix.length,
			selectionEnd + prefix.length,
			selectionDirection
		);
	}

	function expand(): void {
		panel.close();
		expanded = !expanded;

		if (expanded) panel.showModal();
		else panel.show();
		focus();
	}

	// Textarea offsets count each CRLF as one character. Keep the saved line
	// endings when wrapping a selection from a restored draft.
	function sourceOffset(offset: number): number {
		for (const match of body.matchAll(/\r\n/g)) {
			if (match.index >= offset) break;
			offset++;
		}

		return offset;
	}

	function textareaValue(): string {
		return body.replace(/\r\n?/g, '\n');
	}

	function edit(text: string): void {
		// Undo and Redo only supply the textarea value. For a prefix edit,
		// keep the exact saved line endings in the untouched suffix.
		const before = textareaValue();

		if (body !== before && text.endsWith(before)) {
			body = text.slice(0, -before.length) + body;
		} else if (body !== before && before.endsWith(text)) {
			body = body.slice(sourceOffset(before.length - text.length));
		} else body = text;
	}

	export function insertName(name: string): void {
		focus();

		if (document.activeElement !== editor || editor.value !== textareaValue()) {
			issue = 'The editor changed. Check your text and insert again.';

			return;
		}

		// A reference adds to the selected words rather than replacing them.
		const end = editor.selectionEnd;
		const offset = sourceOffset(end);
		const next = body.slice(0, offset) + name + body.slice(offset);

		if (byteLength(next) > 65_536) {
			issue = 'Not enough room for the name. Your text is unchanged.';

			return;
		}

		if (
			displayedProse(name) !== name ||
			displayedProse(next).length !== displayedProse(body).length + name.length
		) {
			issue = 'This name wouldn’t read the same. Your text is unchanged.';

			return;
		}

		insertText(name, end, next);
	}

	function insertText(text: string, offset: number, next: string): void {
		issue = '';
		editor.setSelectionRange(offset, offset);

		// Only insertText keeps the browser's undo stack. Keep the exact draft
		// source even when the textarea's input event normalizes CRLF to LF.
		if (!document.execCommand?.('insertText', false, text))
			editor.setRangeText(text, offset, offset, 'end');
		body = next;
	}

	function format(mark: string): void {
		const closing = mark === '“' ? '”' : mark;
		const { value } = editor;
		let { selectionStart: start, selectionEnd: end } = editor;

		// Touch selection often includes the space after a word. Keep it outside emphasis.
		if (mark === '*' || mark === '_') {
			while (start < end && /\s/u.test(value[start])) start++;

			while (end > start && /\s/u.test(value[end - 1])) end--;
		}

		const from = sourceOffset(start);
		const to = sourceOffset(end);
		const selected = body.slice(from, to);
		const replacement = mark + selected + closing;
		const next = body.slice(0, from) + replacement + body.slice(to);

		if (byteLength(next) > 65_536) {
			issue = 'Not enough room for formatting. Your text is unchanged.';

			return;
		}

		// The reader treats nested, incomplete or excess marks as literal text.
		if (selected && mark !== '“' && displayedProse(next) !== displayedProse(body)) {
			issue = 'Select whole words on one line, outside other formatting.';

			return;
		}

		issue = '';
		editor.setRangeText(replacement, start, end);
		body = next;
		focus();
		editor.setSelectionRange(start + 1, end + 1);
	}

	function keydown(event: KeyboardEvent): void {
		if (event.isComposing || event.repeat) return;
		const key = event.key.toLowerCase();

		if ((event.ctrlKey || event.metaKey) && !event.altKey && (key === 'b' || key === 'i')) {
			event.preventDefault();
			format(key === 'b' ? '*' : '_');

			return;
		}

		composerKeydown(event);
	}
</script>

<dialog
	bind:this={panel}
	open
	aria-label="Members-only composer"
	oncancel={(event) => {
		event.preventDefault();
		if (expanded) expand();
	}}
>
	<form method="post" class="m-composer__root m-marked" class:ooc {onsubmit} autocomplete="off">
		<div class="m-composer__head">
			<label class="m-visually-hidden" for="member-post-register">Posting as</label>
			<select id="member-post-register" class="m-field__control" bind:value={register}>
				<option value="in-character">In character</option>
				<option value="out-of-character">Out of character</option>
			</select>
			{#if !ooc && npc}
				<bdi class="m-composer__speakerName">NPC · {npc}</bdi>
			{:else if !ooc && roles.length === 1}
				<bdi class="m-composer__speakerName">{roles[0].name}</bdi>
			{:else if !ooc && roles.length}
				<label class="m-visually-hidden" for="member-post-character">Character</label>
				<select
					id="member-post-character"
					class="m-field__control m-composer__speakerName"
					bind:value={character}
					autocomplete="off"
					required
				>
					<option value="">Choose a character</option>
					{#each roles as role (role.id)}
						<option value={role.id}>{role.name}</option>
					{/each}
				</select>
			{:else if !ooc}
				<span class="m-composer__speakerName">Narrate</span>
			{/if}
			<div class="m-composer__audience">
				<span class="m-meta"><span class="m-icon" aria-hidden="true">lock</span>Members only</span>
				<button
					class="m-icon-button m-icon-button--variant_standard m-icon-button--size_sm"
					type="button"
					aria-label={expanded ? 'Close full editor' : 'Full editor'}
					title={expanded ? 'Close full editor' : 'Full editor'}
					onclick={expand}
				>
					<span class="m-icon" aria-hidden="true"
						>{expanded ? 'close_fullscreen' : 'open_in_full'}</span
					>
				</button>
			</div>
		</div>
		<label class="m-visually-hidden" for="member-post-body">Write a post</label>
		<textarea
			id="member-post-body"
			class="m-composer__editor"
			bind:this={editor}
			bind:value={textareaValue, edit}
			lang={prefs.writingLanguage || undefined}
			style:font-family={prefs.current.mono ? 'var(--font-mono)' : undefined}
			placeholder={ooc ? 'Talk to the table…' : 'Write a post…'}
			spellcheck="false"
			rows="6"
			maxlength="65536"
			required
			autocomplete="off"
			onkeydown={keydown}
			oninput={() => (issue = '')}
			aria-describedby="private-draft-note"></textarea>
		<div class="m-composer__foot">
			<div class="m-composer__tools" role="group" aria-label="Formatting">
				{#each tools as tool (tool.mark)}
					<button
						type="button"
						class="m-icon-button m-icon-button--variant_standard m-icon-button--size_sm"
						title={tool.label}
						aria-label={tool.label}
						onclick={() => format(tool.mark)}
						><span class="m-icon" aria-hidden="true">{tool.icon}</span></button
					>
				{/each}
			</div>
			{#if requestedRoll}
				<span class="m-field__help">Requested roll: <strong>{notation(requestedRoll)}</strong></span
				>
			{:else}
				<RollPicker bind:roll disabled={false} />
			{/if}
			<button
				type="button"
				class="m-button m-button--variant_text m-button--size_sm"
				aria-expanded={preview}
				disabled={!body && !preview}
				onclick={() => (preview = !preview)}>{preview ? 'Hide preview' : 'Preview post'}</button
			>
			{#if prefs.current.words}<WordCount
					body={displayedProse(body)}
					language={prefs.writingLanguage}
				/>{/if}
			<div class="m-composer__submit">
				<button
					class="m-button m-button--variant_filled"
					type="submit"
					disabled={postBlocked}
					title="Post (Ctrl/⌘ + Enter)"
					aria-keyshortcuts="Control+Enter Meta+Enter"
					><span class="m-icon" aria-hidden="true">send</span>Post</button
				>
			</div>
		</div>
		{#if issue}<p role="alert">{issue}</p>{/if}
		{@render writingTools()}
		{#if preview}
			<section class="preview" aria-label="Post preview">
				<PrivateProse {body} {ooc} preview />
			</section>
		{/if}
	</form>
</dialog>

<style>
	dialog {
		position: static;
		margin: 0;
		width: 100%;
		max-width: none;
		border: 0;
		padding: 0;
		color: var(--ink);
		background: transparent;
	}
	dialog:modal {
		position: fixed;
		inset: 0;
		margin: auto;
		max-height: calc(100dvh - 24px);
		width: min(920px, 96vw);
		padding: 8px;
		background: var(--surface);
		border-radius: var(--radius-lg);
	}
	dialog::backdrop {
		background: var(--scrim);
	}
	dialog:modal textarea {
		height: 55dvh;
	}
	form {
		grid-template-columns: minmax(0, 1fr);
		grid-template-rows: auto;
	}
	.ooc {
		background-color: var(--surface-quiet);
	}
	.ooc textarea {
		font-family: var(--font-ui);
	}
	.m-composer__head,
	.m-composer__foot {
		flex-wrap: wrap;
		padding: 8px 12px;
	}
	.m-composer__submit {
		flex-wrap: wrap;
		justify-content: flex-end;
	}
	.m-composer__speakerName {
		overflow-wrap: anywhere;
	}
	select {
		width: auto;
		min-width: 0;
		max-width: 100%;
		text-overflow: ellipsis;
	}
	.m-meta {
		font: var(--text-ui-meta);
		color: var(--ink-muted);
	}
	.preview {
		border-block-start: 1px solid var(--line);
		padding: 16px 20px;
	}
	p {
		color: var(--danger-ink);
		margin: 0 16px 12px;
	}
	@container composer (max-width: 600px) {
		.m-icon-button,
		.m-button,
		select {
			min-width: 40px;
			min-height: 44px;
		}
	}
</style>
