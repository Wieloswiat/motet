<script lang="ts">
	import type { at_motet_pilot_worlddefs as defs } from '@motet/lexicons';
	import ApplicationField from './ApplicationField.svelte';
	import FieldEditor from './FieldEditor.svelte';
	import { fieldLimit, newFieldId, trimFields } from './fields.js';
	import { fits, sheetMappings } from './sheet.js';

	let { config = $bindable(), isPublic }: { config: defs.Config; isPublic: boolean } = $props();

	const modes = [
		[false, 'Classic', 'Eight optional fields, including traits, appearance and motivation.'],
		[true, 'Custom', `Replace the classic fields with up to ${fieldLimit} of your own.`]
	] as const;

	const id = $props.id();
	let preview = $state(false);
	const custom = $derived(config.sheetFields !== undefined);
	const fields = $derived(config.sheetFields ?? []);

	const questions = $derived(
		(trimFields(config.recruiting?.fields) ?? []).filter(({ id }) => id !== 'pace' && id !== 'name')
	);

	const mappings = $derived(sheetMappings(config));
	const summary: defs.Field = { id: 'summary', kind: 'long', label: 'Summary', required: false };
	const destinations = $derived([summary, ...(trimFields(fields) ?? [])]);

	function confirmReset(event: MouseEvent) {
		if (
			fields.length &&
			!window.confirm(
				'Remove all custom fields from the template? Existing characters won’t change.'
			)
		)
			event.preventDefault();
	}

	function changeFields(next?: defs.Field[]) {
		config.sheetFields = next;

		if (config.sheetMappings)
			config.sheetMappings = config.sheetMappings.filter(
				({ target }) => target === 'summary' || next?.some(({ id }) => id === target)
			);
	}

	function copy(question: defs.Field, target: string) {
		if (target === '+new') {
			target = newFieldId();
			config.sheetFields = [...fields, { ...question, id: target }];
			preview = false;
		}

		const next = mappings.filter((mapping) => mapping.question !== question.id);

		if (target) next.push({ question: question.id, target });
		config.sheetMappings = next;
	}
</script>

<div class="sheet">
	<fieldset class="m-fieldset__root">
		<legend class="m-fieldset__legend">New characters in this World</legend>
		<div class="m-radio__root m-radio__root--variant_cards">
			{#each modes as [useCustom, label, description] (label)}
				<label class="m-radio__item m-radio__item--variant_cards">
					<input
						class="m-radio__control m-radio__control--variant_cards"
						type="radio"
						name={id}
						checked={custom === useCustom}
						onclick={useCustom ? undefined : confirmReset}
						onchange={() => changeFields(useCustom ? [] : undefined)}
					/>
					<span class="m-radio__text m-radio__text--variant_cards">
						<span class="m-radio__label m-radio__label--variant_cards">{label}</span>
						<span class="m-radio__description">{description}</span>
					</span>
				</label>
			{/each}
		</div>
	</fieldset>
	<p class="m-field__help">
		{isPublic ? 'Both include a name, summary and portrait.' : 'Both include a name and summary.'}
		Existing characters keep their fields.
		{#if isPublic && config.recruiting?.fields?.length}
			After a change here, players with pending applications must resubmit before approval.
		{/if}
	</p>
	{#if custom}
		<div class="row">
			<h3>Sheet fields · {fields.length} / {fieldLimit}</h3>
			{#if fields.length}
				<button
					class="m-button m-button--variant_text m-button--size_sm"
					type="button"
					aria-expanded={preview}
					onclick={() => (preview = !preview)}
				>
					<span class="m-icon" aria-hidden="true">visibility</span>{preview
						? 'Close preview'
						: 'Preview fields'}
				</button>
			{/if}
		</div>
		{#if preview && fields.length}
			<fieldset class="preview" disabled>
				<legend class="m-fieldset__legend">Custom fields</legend>
				{#each fields as field (field.id)}<ApplicationField {field} />{/each}
			</fieldset>
		{:else}
			<FieldEditor sheet {fields} change={changeFields} />
		{/if}
	{/if}
	{#if isPublic}
		<div class="applications">
			<h3>From applications</h3>
			{#if config.recruiting?.fields?.length}
				<p class="m-field__help">
					Applicants can keep a draft after acceptance. It includes the character’s name, never
					their posting pace. Only the player can publish it.
				</p>
				{#if questions.length}
					<p class="m-field__help">
						Choose one destination per answer. “New sheet field” copies the question to the custom
						sheet{custom ? '.' : ' and replaces the classic fields.'}
					</p>
					{#each questions as question (question.id)}
						{@const target =
							mappings.find((mapping) => mapping.question === question.id)?.target ?? ''}
						<label class="pair">
							<span class="m-field__label" dir="auto">{question.label || 'New question'}</span>
							<select
								aria-label="Copy {question.label} to"
								value={target}
								onchange={(e) => copy(question, e.currentTarget.value)}
							>
								<option value="">Don’t copy</option>
								{#each destinations as field (field.id)}
									{@const taken = mappings.some(
										(m) => m.target === field.id && m.question !== question.id
									)}
									{@const compatible = fits(question, field)}
									<option value={field.id} disabled={taken || !compatible}
										>{field.label || 'Untitled field'}{taken
											? ' · In use'
											: !compatible
												? ' · Incompatible'
												: ''}</option
									>
								{/each}
								<option value="+new" disabled={fields.length >= fieldLimit}>New sheet field</option>
							</select>
						</label>
					{/each}
				{:else}
					<p class="m-field__help">Add questions in Recruiting to copy more answers.</p>
				{/if}
			{:else}
				<p class="m-field__help">
					To start character drafts from applications, set up a form in Recruiting.
				</p>
			{/if}
		</div>
	{/if}
</div>

<style>
	.sheet,
	.preview,
	.applications,
	.pair {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 16px;
		overflow-wrap: anywhere;
	}
	.row {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		justify-content: space-between;
		gap: 8px;
	}
	h3 {
		font: 600 16px/22px var(--font-ui);
	}
	.preview {
		padding: 16px;
		border: 1px solid var(--line);
		border-radius: var(--radius-md);
		background: var(--surface-raised);
	}
	.applications {
		border-top: 1px solid var(--line);
		padding-top: 20px;
		gap: 12px;
	}
	.pair {
		grid-template-columns: repeat(auto-fit, minmax(min(215px, 100%), 1fr));
		align-items: center;
		gap: 8px;
	}
	select {
		width: 100%;
		min-width: 0;
		font: inherit;
		border: 1px solid var(--line-strong);
		color: var(--ink);
		background: var(--surface-raised);
		padding: 8px;
		min-height: var(--control-h);
		border-radius: var(--radius-control);
	}
</style>
