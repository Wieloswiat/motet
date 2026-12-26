<script lang="ts">
	import { onMount, tick, type Snippet } from 'svelte';
	import type { at_motet_pilot_worlddefs as defs } from '@motet/lexicons';
	import { accountLabel, subscribeAccounts, type Account } from '#lib/components/accounts.js';
	import { onAccountLeave } from '#lib/inbox/resource.svelte.js';
	import { nameTooLong } from '#lib/text.js';
	import ApplicationField, {
		answerIssue,
		trimAnswer
	} from '#lib/world-management/ApplicationField.svelte';
	import { byteLength, fields, publicSheet, type Sheet } from './card.js';
	import { makePortrait } from './portrait.js';
	import CardReferences from './CardReferences.svelte';
	import CharacterMark from './CharacterMark.svelte';
	import SheetBody from './SheetBody.svelte';

	let {
		name = $bindable(),
		summary = $bindable(),
		sheet = $bindable(),
		portraitJpeg = $bindable(),
		removePortrait = $bindable(false),
		preparing = $bindable(false),
		membersOnly = false,
		publicReferences = false,
		world,
		original,
		unsupportedPortrait = false,
		player,
		locked
	}: {
		name: string;
		summary: string;
		sheet: Sheet;
		portraitJpeg?: string;
		removePortrait?: boolean;
		preparing?: boolean;
		membersOnly?: boolean;
		publicReferences?: boolean;
		world?: string;
		original?: string;
		unsupportedPortrait?: boolean;
		player: Account;
		locked: boolean;
	} = $props();

	const [epithet, affiliation, homeland, age, traits, ...biography] = fields;
	let preview = $state(false);
	let picker = $state<string>();
	let inactive = $state(false);
	const links = $derived(publicReferences && !membersOnly);
	let imageError = $state('');
	let heading = $state<HTMLDivElement>();
	const summaryBytes = $derived(byteLength(summary));

	const hasOriginal = $derived(!!original || unsupportedPortrait);

	const src = $derived(
		portraitJpeg ? `data:image/jpeg;base64,${portraitJpeg}` : removePortrait ? undefined : original
	);

	$effect(() => {
		if (locked || preview || !links) picker = undefined;
	});

	onMount(() => {
		if (!links) return;
		const author = player.did;

		function stop() {
			picker = undefined;
			inactive = true;
		}

		const leave = onAccountLeave(stop);

		const unsubscribe = subscribeAccounts(([current]) => {
			if (document.hidden || current?.did !== author || player.did !== author) stop();
			else inactive = false;
		});

		return () => {
			unsubscribe();
			leave();
		};
	});

	function answer(id: string, value: string[]) {
		const entries = sheet.answers ?? [];
		const index = entries.findIndex((item) => item.id === id);
		sheet.answers = index < 0 ? [...entries, { id, value }] : entries.with(index, { id, value });
	}

	function linkIssue(field: defs.Field, value: string) {
		const issue = answerIssue(field, [value]);

		if (issue) return issue;
		let size = byteLength(trimAnswer(value));

		for (const answer of sheet.answers ?? []) {
			if (answer.id !== field.id) {
				for (const text of answer.value) size += byteLength(trimAnswer(text));
			}
		}

		return size > 8192 ? 'Not enough room for the link across all custom fields.' : '';
	}

	async function choose(input: HTMLInputElement) {
		const file = input.files?.[0];
		input.value = '';

		if (!file || locked || preparing) return;
		preparing = true;
		imageError = '';

		try {
			portraitJpeg = await makePortrait(file);
			removePortrait = false;
		} catch {
			imageError = 'Could not use that image. Choose a JPEG, PNG or WebP up to 10 MB.';
		} finally {
			preparing = false;
		}
	}

	function resetPortrait() {
		imageError = '';
		removePortrait = hasOriginal && !portraitJpeg && !removePortrait;
		portraitJpeg = undefined;
	}

	async function togglePreview() {
		preview = !preview;
		await tick();
		heading?.focus();
	}
</script>

{#snippet prose(label: string, limit: number, body: Snippet, custom?: defs.Field)}
	{#if links}
		<CardReferences
			{label}
			locked={locked || inactive}
			{limit}
			{world}
			validate={custom ? (value) => linkIssue(custom, value) : undefined}
			bind:open={picker}
		>
			{@render body()}
		</CardReferences>
	{:else}
		{@render body()}
	{/if}
{/snippet}

{#snippet detail(field: (typeof fields)[number])}
	{@const length = byteLength(sheet[field.key] ?? '')}
	<div class="m-field__root">
		<label class="m-field__label" for="sheet-{field.key}">{field.label}</label>
		{#if field.limit > 640}
			<div class="m-textarea__root">
				<textarea
					id="sheet-{field.key}"
					class="m-textarea__control m-textarea__control--face_reading"
					rows="3"
					bind:value={sheet[field.key]}
					disabled={locked}
					aria-invalid={length > field.limit}></textarea>
			</div>
		{:else}
			<div class="m-input__root">
				<input
					id="sheet-{field.key}"
					class="m-input__control"
					bind:value={sheet[field.key]}
					disabled={locked}
					aria-invalid={length > field.limit}
				/>
			</div>
		{/if}
		{#if length > field.limit}
			<span class="m-field__help over">{length} / {field.limit} bytes</span>
		{/if}
	</div>
{/snippet}

{#snippet summaryField()}
	<div class="m-field__root">
		<label class="m-field__label" for="character-summary">Summary (optional)</label>
		<div class="m-textarea__root">
			<textarea
				id="character-summary"
				class="m-textarea__control m-textarea__control--face_reading"
				rows="5"
				bind:value={summary}
				disabled={locked}
				aria-describedby="summary-count"
				aria-invalid={summaryBytes > 8192}></textarea>
			<div class="m-textarea__footer">
				<span
					class="m-textarea__counter"
					id="summary-count"
					data-state={summaryBytes > 8192 ? 'over' : 'ok'}>{summaryBytes} / 8192 bytes</span
				>
			</div>
		</div>
	</div>
{/snippet}

<div class="editor" spellcheck={membersOnly ? false : undefined}>
	<div class="heading" bind:this={heading} tabindex="-1">
		<h3>{preview ? 'Sheet preview' : 'Character details'}</h3>
		<button
			class="m-button m-button--variant_outline m-button--size_sm"
			type="button"
			disabled={preparing || (!preview && !name.trim())}
			onclick={togglePreview}
		>
			<span class="m-icon" aria-hidden="true">{preview ? 'edit' : 'visibility'}</span>
			{preview ? 'Back to fields' : 'Preview sheet'}
		</button>
	</div>
	{#if preview}
		<SheetBody
			card={{ name: name.trim(), summary, sheet: publicSheet(sheet) }}
			{membersOnly}
			publicReferences={links}
			portrait={src}
			author={player.did}
			player={accountLabel(player)}
		/>
	{:else}
		<div class="identity" class:without-portrait={membersOnly}>
			{#if !membersOnly}
				<div class="m-upload__root">
					<label class="m-field__label" for="portrait">Portrait</label>
					<label class="m-upload__dropzone" for="portrait">
						<input
							id="portrait"
							aria-label="Portrait"
							type="file"
							accept="image/jpeg,image/png,image/webp"
							disabled={locked || preparing}
							onchange={(event) => choose(event.currentTarget)}
						/>
						{#if src}
							<CharacterMark {name} {src} />
						{:else}
							<span class="m-icon m-upload__icon" aria-hidden="true">add_photo_alternate</span>
						{/if}
						<span class="m-upload__title" class:overlay={src}>
							{preparing
								? 'Preparing…'
								: src || (unsupportedPortrait && !removePortrait)
									? 'Change portrait'
									: 'Add a portrait'}
						</span>
						{#if !src}<span class="m-upload__hint">3:4 centre crop</span>{/if}
					</label>
					{#if unsupportedPortrait && !src && !removePortrait}
						<span class="m-field__help"
							>Motet can’t display this portrait. You can keep, replace or remove it.</span
						>
					{/if}
					{#if src || hasOriginal}
						<button
							type="button"
							class="m-button m-button--variant_text m-button--size_sm"
							disabled={locked || preparing}
							onclick={resetPortrait}
						>
							{removePortrait || (hasOriginal && portraitJpeg)
								? 'Restore portrait'
								: 'Remove portrait'}
						</button>
					{/if}
				</div>
			{/if}
			<div class="names">
				<div class="m-field__root">
					<label class="m-field__label" for="character-name">Name</label>
					<div class="m-input__root">
						<input
							id="character-name"
							class="m-input__control"
							bind:value={name}
							disabled={locked}
							maxlength="640"
							required
							aria-describedby="name-help"
							aria-invalid={nameTooLong(name.trim())}
						/>
					</div>
					<span class="m-field__help" id="name-help"
						>Up to 64 characters.{sheet.fields ? '' : ' Other fields are optional.'}</span
					>
				</div>
				{#if sheet.fields}
					{@render prose('Summary', 8192, summaryField)}
				{:else}
					{@render detail(epithet)}
					{@render detail(affiliation)}
				{/if}
			</div>
		</div>
		{#if imageError}<p class="over" role="alert">{imageError}</p>{/if}
		{#if sheet.fields}
			{#if sheet.fields.length}
				<fieldset class="custom" disabled={locked}>
					<legend class="m-fieldset__legend">Custom fields</legend>
					<span class="m-field__help">
						{membersOnly ? 'World members' : 'Anyone'} can see your answers and a copy of these fields,
						including hints and options.
					</span>
					{#each sheet.fields as field (field.id)}
						{#snippet entry()}
							<ApplicationField
								{field}
								value={sheet.answers?.find(({ id }) => id === field.id)?.value}
								change={(value) => answer(field.id, value)}
							/>
						{/snippet}
						{#if field.kind === 'long'}
							{@render prose(field.label, 4096, entry, field)}
						{:else}
							{@render entry()}
						{/if}
					{/each}
				</fieldset>
			{/if}
		{:else}
			<div class="facts">
				{@render detail(homeland)}
				{@render detail(age)}
			</div>
			{@render detail(traits)}
			{@render prose('Summary', 8192, summaryField)}
			{#each biography as field (field.key)}
				{#snippet section()}{@render detail(field)}{/snippet}
				{@render prose(field.label, field.limit, section)}
			{/each}
		{/if}
		<button
			type="button"
			class="m-button m-button--variant_outline"
			disabled={!name.trim() || preparing}
			onclick={togglePreview}
		>
			<span class="m-icon" aria-hidden="true">visibility</span>Review character
		</button>
	{/if}
</div>

<style>
	.editor,
	.custom,
	.names {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 16px;
	}
	.editor {
		container-type: inline-size;
	}
	.custom {
		min-width: 0;
		border: 0;
		margin: 0;
		padding: 0;
	}
	.heading {
		display: flex;
		flex-wrap: wrap;
		gap: 8px;
		align-items: center;
		justify-content: space-between;
		scroll-margin-block: 96px;
	}
	h3 {
		margin: 0;
		font: var(--text-ui-title);
	}
	.identity,
	.facts {
		display: grid;
		grid-template-columns: minmax(0, 1fr) minmax(88px, 30%);
		align-items: start;
		gap: 16px;
	}
	.identity {
		grid-template-columns: minmax(120px, 26%) minmax(0, 1fr);
	}
	.without-portrait {
		grid-template-columns: minmax(0, 1fr);
	}
	.m-upload__dropzone {
		aspect-ratio: 3/4;
		width: 100%;
		overflow: hidden;
		padding: 8px;
		box-sizing: border-box;
		align-content: center;
	}
	.overlay {
		position: absolute;
		bottom: 0;
		padding: 6px;
		justify-self: stretch;
		background: var(--surface-raised);
		color: var(--ink);
	}
	.m-upload__root button {
		padding-inline: 4px;
		white-space: normal;
	}
	.over {
		color: var(--danger-ink);
		margin: 0;
	}
	@container (max-width: 410px) {
		.identity {
			grid-template-columns: minmax(0, 1fr);
		}
		.m-upload__root {
			width: min(100%, 140px);
			justify-self: center;
			text-align: center;
		}
	}
</style>
