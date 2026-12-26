<script module lang="ts">
	import type { at_motet_pilot_worlddefs as defs } from '@motet/lexicons';
	import { byteLength } from '#lib/text.js';

	// Match the word limit at the World host (Rust str::split_whitespace).
	function words(value: string) {
		return value.match(/\P{White_Space}+/gu)?.length ?? 0;
	}

	// Rust trims Unicode white space, not the byte order mark.
	export function trimAnswer(value: string) {
		return value.replace(/^\p{White_Space}+|(?<!\p{White_Space})\p{White_Space}+$/gu, '');
	}

	export function invalidText(text: string, max: number, multiline = false) {
		return (
			byteLength(text) > max || /\p{Cc}/u.test(multiline ? text.replace(/[\t\n\r]/g, '') : text)
		);
	}

	export function answerIssue(field: defs.Field, value: string[]) {
		const first = trimAnswer(value[0] ?? '');

		if (!first) return field.required ? 'Answer this question.' : '';

		if (field.kind === 'number' && !/^-?\d{1,15}$/.test(first))
			return 'Enter a whole number with up to 15 digits.';

		if (field.kind === 'long') {
			if (field.limit && words(first) > field.limit) return `Use at most ${field.limit} words.`;

			if (invalidText(first, 4096, true)) return 'Use plain text up to 4,096 bytes.';
		} else if (invalidText(first, 256)) return 'Use a single line up to 256 bytes.';

		return '';
	}
</script>

<script lang="ts">
	let {
		field,
		value = [],
		change,
		validate = false
	}: {
		field: defs.Field;
		value?: string[];
		change?: (value: string[]) => void;
		validate?: boolean;
	} = $props();

	const id = $props.id();
	const text = $derived(value[0] ?? '');
	const issue = $derived(validate || text ? answerIssue(field, value) : '');
</script>

<div class="m-field__root">
	{#if field.kind === 'choice'}
		<fieldset class="m-fieldset__root" aria-describedby="{id}-help">
			<legend class="m-fieldset__legend">{field.label}{field.required ? '' : ' (optional)'}</legend>
			{#if field.multiple}
				{#each field.options ?? [] as option, i (i)}
					<label class="m-checkbox__root">
						<input
							class="m-checkbox__control"
							type="checkbox"
							checked={value.includes(option)}
							onchange={(e) =>
								change?.(
									e.currentTarget.checked ? [...value, option] : value.filter((v) => v !== option)
								)}
						/>
						<span class="m-checkbox__text"><span class="m-checkbox__label">{option}</span></span>
					</label>
				{/each}
			{:else}
				<div class="m-radio__root">
					{#each field.options ?? [] as option, i (i)}
						<label class="m-radio__item">
							<input
								class="m-radio__control"
								type="radio"
								name={id}
								checked={text === option}
								required={field.required}
								onchange={() => change?.([option])}
							/>
							<span class="m-radio__text"><span class="m-radio__label">{option}</span></span>
						</label>
					{/each}
					{#if !field.required && text}
						<button
							class="m-button m-button--variant_text m-button--size_sm"
							type="button"
							onclick={() => change?.([])}>Clear choice</button
						>
					{/if}
				</div>
			{/if}
		</fieldset>
	{:else}
		<label class="m-field__label" for={id}>{field.label}{field.required ? '' : ' (optional)'}</label
		>
		{#if field.kind === 'long'}
			<div class="m-textarea__root">
				<textarea
					class="m-textarea__control m-textarea__control--face_reading"
					{id}
					rows="6"
					value={text}
					oninput={(e) => change?.([e.currentTarget.value])}
					maxlength="4096"
					required={field.required}
					aria-describedby="{id}-help"
					aria-invalid={!!issue}></textarea>
				<div class="m-textarea__footer">
					<span class="m-textarea__counter" data-state={issue ? 'over' : 'ok'}
						>{words(text)}{field.limit ? ` / ${field.limit}` : ''} words · {byteLength(text)} / 4096 bytes</span
					>
				</div>
			</div>
		{:else}
			<div class="m-input__root">
				<input
					class="m-input__control"
					type="text"
					inputmode={field.kind === 'number' ? 'numeric' : 'text'}
					{id}
					value={text}
					oninput={(e) => change?.([e.currentTarget.value])}
					maxlength={field.kind === 'number' ? 16 : 256}
					required={field.required}
					aria-describedby="{id}-help"
					aria-invalid={!!issue}
				/>
			</div>
		{/if}
	{/if}
	<div id="{id}-help">
		{#if field.hint}<p class="m-field__help">{field.hint}</p>{/if}
		{#if issue}<p class="m-field__help" data-tone="danger">{issue}</p>{/if}
	</div>
</div>
