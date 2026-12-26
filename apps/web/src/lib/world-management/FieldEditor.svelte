<script lang="ts">
	import type { at_motet_pilot_worlddefs as defs } from '@motet/lexicons';
	import LocalSwitch from '#lib/components/LocalSwitch.svelte';
	import { fieldLimit, newFieldId } from './fields.js';

	const kinds = [
		['short', 'Short text'],
		['long', 'Long text'],
		['choice', 'Choice'],
		['number', 'Number']
	];

	let {
		fields,
		change,
		sheet = false
	}: {
		fields: defs.Field[];
		change: (fields: defs.Field[]) => void;
		sheet?: boolean;
	} = $props();

	let selected = $state('');

	function edit(field: defs.Field) {
		change(fields.map((item) => (item.id === field.id ? field : item)));
	}

	function changeKind(field: defs.Field, kind: string) {
		edit({
			...field,
			kind,
			options: kind === 'choice' ? ['', ''] : undefined,
			multiple: undefined,
			limit: undefined
		});
	}

	function move(index: number, to: number) {
		const next = fields.slice();
		next.splice(to, 0, ...next.splice(index, 1));
		change(next);
	}

	function add() {
		selected = newFieldId();
		change([...fields, { id: selected, kind: 'short', label: '', required: false }]);
	}
</script>

<div class="questions">
	{#each fields as field, i (field.id)}
		{@const fixed = field.id === 'name' || field.id === 'pace'}
		{@const open = selected === field.id}
		<div class="fbox" class:open>
			<div class="fhead">
				<button
					class="fbtn"
					type="button"
					aria-expanded={open}
					onclick={() => (selected = open ? '' : field.id)}
				>
					<span class="m-icon" aria-hidden="true">{open ? 'expand_less' : 'expand_more'}</span>
					<span
						><strong>{field.label || (sheet ? 'New field' : 'New question')}</strong><span
							class="m-field__help"
							>{kinds.find(([kind]) => kind === field.kind)?.[1]}{fixed ? ' · Built in' : ''}</span
						></span
					>
				</button>
				{#if fixed}
					<span class="m-field__help"
						><span class="m-icon" aria-hidden="true">lock</span>Required</span
					>
				{:else}
					<LocalSwitch
						label="Required"
						checked={field.required}
						change={(required) => edit({ ...field, required })}
					/>
				{/if}
			</div>
			{#if open}
				<div class="fedit">
					<div class="pair">
						<label class="m-field__root"
							><span class="m-field__label">{sheet ? 'Field label' : 'Question'}</span><span
								class="m-input__root"
								><input
									class="m-input__control"
									value={field.label}
									maxlength="160"
									required
									oninput={(e) => edit({ ...field, label: e.currentTarget.value })}
								/></span
							></label
						>
						<label class="m-field__root"
							><span class="m-field__label">Help under it</span><span class="m-input__root"
								><input
									class="m-input__control"
									value={field.hint ?? ''}
									maxlength="320"
									oninput={(e) => edit({ ...field, hint: e.currentTarget.value || undefined })}
								/></span
							></label
						>
					</div>
					{#if field.id !== 'name'}
						<fieldset class="m-fieldset__root">
							<legend class="m-fieldset__legend">{sheet ? 'Field type' : 'Answer'}</legend>
							<div class="row">
								{#each kinds as [kind, label] (kind)}
									{#if !fixed || kind === 'short' || kind === 'choice'}
										<button
											type="button"
											class="m-chip m-chip--kind_filter"
											aria-pressed={field.kind === kind}
											onclick={() => {
												if (field.kind !== kind) changeKind(field, kind);
											}}>{label}</button
										>
									{/if}
								{/each}
							</div>
						</fieldset>
					{/if}
					{#if field.kind === 'choice'}
						{@const options = field.options ?? []}
						<fieldset class="options">
							<legend class="m-fieldset__legend">Options</legend>
							{#each options as option, j (j)}
								<div class="option">
									<div class="m-input__root">
										<input
											class="m-input__control"
											aria-label="Option {j + 1}"
											required
											maxlength="96"
											value={option}
											oninput={(e) =>
												edit({ ...field, options: options.with(j, e.currentTarget.value) })}
										/>
									</div>
									<button
										type="button"
										class="m-icon-button m-icon-button--variant_standard"
										aria-label="Remove option {j + 1}"
										disabled={options.length <= 1}
										onclick={() =>
											edit({
												...field,
												options: options.toSpliced(j, 1),
												multiple: options.length > 2 ? field.multiple : undefined
											})}><span class="m-icon" aria-hidden="true">close</span></button
									>
								</div>
							{/each}
							<button
								type="button"
								class="m-button m-button--variant_text"
								disabled={options.length >= 12}
								onclick={() => edit({ ...field, options: [...options, ''] })}
								><span class="m-icon" aria-hidden="true">add</span>Add an option</button
							>
							{#if !fixed && options.length > 1}<LocalSwitch
									label={sheet
										? 'Players can pick more than one'
										: 'Applicants can pick more than one'}
									checked={!!field.multiple}
									change={(multiple) => edit({ ...field, multiple })}
								/>{/if}
						</fieldset>
					{:else if field.kind === 'long'}
						<label class="m-field__root"
							><span class="m-field__label">Word limit</span><span class="m-input__root"
								><input
									class="m-input__control"
									type="number"
									min="1"
									max="600"
									value={field.limit ?? ''}
									oninput={(e) =>
										edit({
											...field,
											limit: e.currentTarget.value ? e.currentTarget.valueAsNumber : undefined
										})}
								/></span
							></label
						>
					{/if}
					<div class="row">
						{#if !fixed}
							<button
								type="button"
								class="m-button m-button--variant_text m-button--tone_danger"
								onclick={() => change(fields.toSpliced(i, 1))}
								><span class="m-icon" aria-hidden="true">delete</span>Remove field</button
							>
						{/if}
						<div>
							<button
								type="button"
								class="m-icon-button m-icon-button--variant_standard"
								disabled={!i}
								aria-label="Move up"
								onclick={() => move(i, i - 1)}
								><span class="m-icon" aria-hidden="true">arrow_upward</span></button
							>
							<button
								type="button"
								class="m-icon-button m-icon-button--variant_standard"
								disabled={i === fields.length - 1}
								aria-label="Move down"
								onclick={() => move(i, i + 1)}
								><span class="m-icon" aria-hidden="true">arrow_downward</span></button
							>
						</div>
						<button
							type="button"
							class="m-button m-button--variant_tonal"
							onclick={() => (selected = '')}>Done</button
						>
					</div>
				</div>
			{/if}
		</div>
	{/each}
</div>
<button
	type="button"
	class="m-button m-button--variant_outline"
	disabled={fields.length >= fieldLimit}
	onclick={add}><span class="m-icon" aria-hidden="true">add</span>Add a field</button
>

<style>
	.fedit,
	.questions,
	.options,
	.pair {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 16px;
		overflow-wrap: anywhere;
	}
	.questions,
	.options {
		gap: 8px;
	}
	.pair {
		grid-template-columns: repeat(auto-fit, minmax(min(215px, 100%), 1fr));
	}
	.row,
	.option,
	.fhead,
	.fbtn {
		display: flex;
		align-items: center;
		gap: 8px;
	}
	.row {
		justify-content: space-between;
		flex-wrap: wrap;
	}
	.option > div,
	.fbtn {
		flex: 1;
		min-width: 0;
	}
	.fbox {
		border: 1px solid var(--line);
		border-radius: var(--radius-md);
		background: var(--surface-raised);
	}
	.fbox.open {
		border-color: var(--line-strong);
		box-shadow: var(--elevation-1);
	}
	.fhead {
		padding-inline: 12px;
		min-height: 64px;
		flex-wrap: wrap;
	}
	.fbtn {
		text-align: start;
		cursor: pointer;
		flex-basis: 160px;
		padding-block: 8px;
	}
	.fedit {
		padding: 16px;
		border-top: 1px solid var(--line);
	}
	.questions + button,
	.options > button {
		justify-self: start;
	}
</style>
