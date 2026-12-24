<script lang="ts">
	import { byteLength } from './card.js';

	let {
		name = $bindable(),
		summary = $bindable(),
		locked
	}: { name: string; summary: string; locked: boolean } = $props();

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
