<script lang="ts">
	import { byteLength, fields, type Sheet } from './card.js';

	let {
		name = $bindable(),
		summary = $bindable(),
		sheet = $bindable(),
		locked
	}: { name: string; summary: string; sheet: Sheet; locked: boolean } = $props();

	let summaryBytes = $derived(byteLength(summary));
</script>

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
		/>
	</div>
	<span class="m-field__help" id="name-help">Up to 64 characters.</span>
</div>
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

<details open={locked && fields.some(({ key }) => !!sheet[key])}>
	<summary>Character details</summary>
	<div class="fields">
		{#each fields as field (field.key)}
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
					<span class="m-field__help">{length} / {field.limit} bytes</span>
				{/if}
			</div>
		{/each}
	</div>
</details>

<style>
	summary {
		cursor: pointer;
		font: var(--text-ui-title);
		padding-block: 8px;
	}
	.fields {
		display: grid;
		gap: 16px;
		margin-top: 8px;
	}
	.fields .m-field__help {
		color: var(--danger-ink);
	}
</style>
