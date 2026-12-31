<script lang="ts">
	import { tick } from 'svelte';
	import { format, tools, type Tool } from '#lib/lore/Format.js';
	import FormatPages from '#lib/lore/FormatPages.svelte';
	import { ancestors, qualifiedTitle } from '#lib/lore/pages.js';
	import { byteLength } from '#lib/text.js';
	import type { Content, Library } from './api.js';
	import KeepVersion from './KeepVersion.svelte';
	import Reader from './Reader.svelte';

	let {
		draft = $bindable(),
		keepVersion = $bindable(),
		retaining,
		page,
		pages,
		locked,
		onsave,
		canSave,
		oncancel
	}: {
		draft: Content;
		keepVersion: boolean;
		retaining?: boolean;
		page?: string;
		pages: Library['pages'];
		locked: boolean;
		canSave: boolean;
		onsave: () => void;
		oncancel: () => void;
	} = $props();

	const index = $derived(new Map(pages.map((item) => [item.page, item])));
	const titles = $derived(new Map(pages.map((item) => [item.page, qualifiedTitle(item, index)])));
	const choices = $derived(pages.filter((item) => item.page !== page));

	const parents = $derived(
		choices
			.filter((item) => !ancestors(item, index).some((parent) => parent.page === page))
			.map((item) => item.page)
	);

	const related = $derived(
		choices.filter((item) => !draft.links.includes(item.page)).map((item) => item.page)
	);

	const bytes = $derived(byteLength(draft.body));
	let body = $state<HTMLTextAreaElement>();
	let preview = $state(false);
	let issue = $state('');

	function apply(tool: Tool) {
		if (locked || !body) return;
		const change = format(body.value, body.selectionStart, body.selectionEnd, tool);

		if ('issue' in change) {
			issue = change.issue;

			return;
		}

		const { from, to, text } = change;

		if (byteLength(body.value.slice(0, from) + text + body.value.slice(to)) > 16384) {
			issue = 'Not enough room for formatting.';

			return;
		}

		issue = '';
		body.setRangeText(text, from, to);
		draft.body = body.value;
		body.setSelectionRange(from + change.start, from + change.end);
		void tick().then(() => body?.focus());
	}

	function problem() {
		if (!draft.title.trim() || byteLength(draft.title.trim()) > 360)
			return 'Enter a title up to 360 bytes.';

		if (bytes > 16384) return 'Shorten the text to 16,384 bytes or fewer.';

		if (
			draft.info.some(
				(f) =>
					!f.label.trim() ||
					!f.value.trim() ||
					byteLength(f.label.trim()) > 120 ||
					byteLength(f.value.trim()) > 360
			)
		)
			return 'Complete each fact. Use up to 120 bytes for its name and 360 for its value.';

		if (draft.parent && !parents.includes(draft.parent)) return 'Choose a different parent page.';

		if (draft.links.some((id) => !index.has(id))) return 'Remove links to unavailable pages.';

		return '';
	}

	function save() {
		if (locked || !canSave) return;
		issue = problem();

		if (!issue) onsave();
		else preview = false;
	}
</script>

<div class="line">
	<h2>{page ? 'Edit page' : 'New lore page'}</h2>
	<button
		class="m-button m-button--variant_outline m-button--size_sm"
		type="button"
		aria-expanded={preview}
		onclick={() => (preview = !preview)}
	>
		<span class="m-icon" aria-hidden="true">{preview ? 'edit' : 'visibility'}</span>{preview
			? 'Back to editing'
			: 'Preview'}
	</button>
</div>
{#if preview}
	<section aria-label="Page preview"><Reader page={draft} {pages} /></section>
{:else}
	<fieldset disabled={locked} oninput={() => (issue = '')} spellcheck="false">
		<label class="m-field__root"
			><span class="m-field__label">Title</span><span class="m-input__root"
				><input
					class="m-input__control"
					maxlength="360"
					required
					autocomplete="off"
					bind:value={draft.title}
				/></span
			></label
		>
		{#if parents.length || draft.parent}
			<FormatPages
				label="Parent page"
				empty="Top level"
				choices={parents}
				{titles}
				selected={draft.parent}
				onpick={(id) => (draft.parent = id || undefined)}
			/>
		{/if}
		<div class="m-textarea__root">
			<div class="line">
				<span class="m-field__label">Page text</span>
				<span class="m-meta" class:over={bytes > 16384}>{bytes} / 16,384 bytes</span>
			</div>
			<div class="m-composer__tools" role="group" aria-label="Formatting">
				{#each tools as tool (tool.label)}
					<button
						class="m-icon-button m-icon-button--variant_standard m-icon-button--size_sm"
						type="button"
						aria-label={tool.label}
						title={tool.label}
						onclick={() => apply(tool.label)}
						><span class="m-icon" aria-hidden="true">{tool.icon}</span></button
					>
				{/each}
			</div>
			<textarea
				class="m-textarea__control m-textarea__control--face_reading"
				aria-label="Page text"
				autocomplete="off"
				rows="12"
				maxlength="16384"
				style="--rows:12"
				bind:this={body}
				bind:value={draft.body}
				placeholder="Leave blank for a stub"></textarea>
		</div>
		{#each draft.info as fact, i (i)}
			<div class="fact">
				<span class="m-input__root"
					><input
						class="m-input__control"
						aria-label={`Fact ${i + 1} name`}
						autocomplete="off"
						placeholder="Name"
						maxlength="120"
						bind:value={fact.label}
					/></span
				>
				<span class="m-input__root"
					><input
						class="m-input__control"
						aria-label={`Fact ${i + 1} value`}
						autocomplete="off"
						placeholder="Value"
						maxlength="360"
						bind:value={fact.value}
					/></span
				>
				<button
					class="m-icon-button"
					type="button"
					aria-label={`Remove fact ${i + 1}`}
					onclick={() => draft.info.splice(i, 1)}
					><span class="m-icon" aria-hidden="true">close</span></button
				>
			</div>
		{/each}
		{#if draft.info.length < 8}
			<button
				type="button"
				class="m-button m-button--variant_outline m-button--size_sm"
				onclick={() => draft.info.push({ label: '', value: '' })}>Add fact</button
			>
		{/if}
		{#if related.length && draft.links.length < 16}
			<FormatPages
				label="Related pages"
				empty="Add link"
				choices={related}
				{titles}
				onpick={(id) => {
					if (id) draft.links.push(id);
				}}
			/>
		{/if}
		{#if draft.links.length}
			<div class="line">
				{#each draft.links as id (id)}
					{@const title = titles.get(id) ?? 'Unavailable'}
					<button
						type="button"
						class="m-chip m-chip--kind_fact"
						aria-label={`Remove link to ${title}`}
						onclick={() => (draft.links = draft.links.filter((item) => item !== id))}
					>
						<bdi>{title}</bdi><span class="m-icon" aria-hidden="true">close</span>
					</button>
				{/each}
			</div>
		{/if}
	</fieldset>
{/if}
<KeepVersion bind:checked={keepVersion} disabled={locked} {retaining} />
{#if issue}<p role="alert">{issue}</p>{/if}
<div class="line">
	<button type="button" class="m-button m-button--variant_text" onclick={oncancel}>Cancel</button>
	<button
		type="button"
		class="m-button m-button--variant_filled"
		disabled={locked || !canSave}
		onclick={save}>Save page</button
	>
</div>

<style>
	.line,
	.m-composer__tools {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 8px;
	}
	.line {
		justify-content: space-between;
	}
	h2 {
		font: 600 24px/30px var(--font-ui);
	}
	fieldset {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 14px;
		min-width: 0;
	}
	fieldset > button {
		justify-self: start;
	}
	.fact {
		display: grid;
		grid-template-columns: minmax(0, 2fr) minmax(0, 3fr) auto;
		gap: 8px;
	}
	.fact > * {
		min-width: 0;
	}
	.m-chip {
		max-width: 100%;
		height: auto;
		white-space: normal;
	}
	.over,
	[role='alert'] {
		color: var(--danger-ink);
	}
</style>
