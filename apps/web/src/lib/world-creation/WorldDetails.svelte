<script lang="ts">
	import { nameTooLong } from '#lib/text.js';
	import { worldHandle } from './handle.js';

	let {
		domain,
		name = $bindable(''),
		input = $bindable(''),
		busy = false,
		button,
		oncreate
	}: {
		domain: string | null;
		name?: string;
		input?: string;
		busy?: boolean;
		button: string;
		oncreate: (handle: string, name: string) => void;
	} = $props();

	let suggestion = '';
	const handle = $derived(worldHandle(input, domain));
	const longName = $derived(nameTooLong(name.trim()));
	const invalid = $derived(!!input && !handle);

	function suggestHandle(event: Event & { currentTarget: HTMLInputElement }): void {
		if (!domain || input !== suggestion) return;

		suggestion = event.currentTarget.value
			.toLowerCase()
			.replace(/[^a-z0-9]+/g, '-')
			.slice(0, 63)
			.replace(/^-|-$/g, '');
		input = suggestion;
	}
</script>

<form
	onsubmit={(event) => {
		event.preventDefault();
		if (handle && name.trim() && !longName && !busy) oncreate(handle, name.trim());
	}}
>
	<div class="m-field__root">
		<label class="m-field__label" for="world-name">World name</label>
		<div class="m-input__root">
			<input
				class="m-input__control"
				id="world-name"
				bind:value={name}
				oninput={suggestHandle}
				aria-invalid={longName}
				aria-describedby={longName ? 'name-error' : undefined}
				maxlength="640"
				required
				disabled={busy}
			/>
		</div>
		{#if longName}<p class="m-field__help" data-tone="danger" id="name-error">
				Enter a name of up to 64 characters (640 bytes).
			</p>{/if}
	</div>
	<div class="m-field__root">
		<label class="m-field__label" for="world-handle">World handle</label>
		<div class="m-input__root">
			<input
				class="m-input__control"
				id="world-handle"
				bind:value={input}
				placeholder={domain ? 'your-world' : 'your-world.example.com'}
				autocomplete="off"
				autocapitalize="none"
				spellcheck="false"
				required
				disabled={busy}
				aria-invalid={invalid}
				aria-describedby="world-handle-help"
			/>
			{#if domain && !input.includes('.')}
				<span class="m-input__addon" data-side="end" aria-hidden="true">.{domain}</span>
			{/if}
		</div>
		<p class="m-field__help" data-tone={invalid ? 'danger' : undefined} id="world-handle-help">
			{#if invalid && domain}
				Use 1–63 letters, digits or internal hyphens before .{domain}.
			{:else if handle}
				@{handle}
			{:else if domain}
				Your handle will end in .{domain}.
			{:else}
				Enter a full handle, including its domain.
			{/if}
		</p>
	</div>
	<div class="actions">
		<button
			class="m-button m-button--variant_filled"
			type="submit"
			disabled={busy || !handle || !name.trim() || longName}>{button}</button
		>
	</div>
</form>

<style>
	form {
		display: flex;
		flex-direction: column;
		gap: 16px;
	}
	.m-input__addon {
		max-width: 62%;
		overflow: hidden;
	}
	p {
		overflow-wrap: anywhere;
	}
</style>
