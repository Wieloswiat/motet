<script lang="ts">
	import { tick } from 'svelte';
	import { accountLabel, type Account } from '#lib/components/accounts.js';
	import { nameTooLong } from '#lib/text.js';
	import { byteLength, fields, type Sheet } from './card.js';
	import { makePortrait } from './portrait.js';
	import CharacterMark from './CharacterMark.svelte';
	import SheetBody from './SheetBody.svelte';

	let {
		name = $bindable(),
		summary = $bindable(),
		sheet = $bindable(),
		portraitJpeg = $bindable(),
		removePortrait = $bindable(false),
		preparing = $bindable(),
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
		preparing: boolean;
		original?: string;
		unsupportedPortrait?: boolean;
		player: Account;
		locked: boolean;
	} = $props();

	const [epithet, affiliation, homeland, age, traits, ...biography] = fields;
	let preview = $state(false);
	let imageError = $state('');
	let heading = $state<HTMLDivElement>();
	const summaryBytes = $derived(byteLength(summary));

	const hasOriginal = $derived(!!original || unsupportedPortrait);

	const src = $derived(
		portraitJpeg ? `data:image/jpeg;base64,${portraitJpeg}` : removePortrait ? undefined : original
	);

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

<div class="editor">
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
			card={{ name: name.trim(), summary, sheet }}
			portrait={src}
			author={player.did}
			player={accountLabel(player)}
		/>
	{:else}
		<div class="identity">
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
						>Up to 64 characters. Other fields are optional.</span
					>
				</div>
				{@render detail(epithet)}
				{@render detail(affiliation)}
			</div>
		</div>
		{#if imageError}<p class="over" role="alert">{imageError}</p>{/if}
		<div class="facts">
			{@render detail(homeland)}
			{@render detail(age)}
		</div>
		{@render detail(traits)}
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
		{#each biography as field (field.key)}
			{@render detail(field)}
		{/each}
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
	.names {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 16px;
	}
	.editor {
		container-type: inline-size;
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
