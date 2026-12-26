<script module lang="ts">
	import type { at_motet_pilot_worlddefs as defs } from '@motet/lexicons';
	import ApplicationField, { invalidText } from './ApplicationField.svelte';
	import { fieldIssue, trimFields } from './fields.js';

	const defaults: defs.Field[] = [
		{
			id: 'pace',
			kind: 'choice',
			label: 'How often can you post?',
			options: ['More than once a week', 'About once a week', 'Less often'],
			required: true
		},
		{ id: 'name', kind: 'short', label: 'Character name', required: true },
		{
			id: 'pitch',
			kind: 'long',
			label: 'Character pitch',
			hint: 'Who are they and how do they fit into this World?',
			required: false,
			limit: 300
		}
	];

	const policies = [
		['invite', 'Invite only', 'Invite each player yourself.'],
		['approval', 'Applications', 'Review each player before they join.'],
		['open', 'Open', 'Anyone signed in can join.']
	];

	export function buildRecruiting(details: defs.Details): defs.Recruiting | undefined {
		const call = details.config?.recruiting;

		if (!call) return;

		return {
			...call,
			title: call.title?.trim() || undefined,
			notice: call.notice?.trim() || undefined,
			fields: trimFields(call.fields)
		};
	}

	export function recruitingIssue(details: defs.Details) {
		const call = buildRecruiting(details);

		if (!call) return '';

		if (invalidText(call.title ?? '', 240) || invalidText(call.notice ?? '', 3000, true))
			return 'Use up to 240 bytes for the title and 3,000 bytes for the notice.';

		if (
			call.seats !== undefined &&
			(!Number.isInteger(call.seats) || call.seats < 0 || call.seats > 100)
		)
			return 'Choose a whole number of seats from 0 to 100.';

		return fieldIssue(call.fields ?? [], false);
	}
</script>

<script lang="ts">
	import { applicationSteps } from './recruiting.js';
	import FieldEditor from './FieldEditor.svelte';

	let { details = $bindable() }: { details: defs.Details } = $props();
	const id = $props.id();
	const call = $derived(details.config?.recruiting ?? {});
	const fields = $derived(call.fields ?? []);
	const inviteOnly = $derived(details.joinPolicy === 'invite');

	const hasAnnouncement = $derived(
		[call.title, call.notice, call.closesAt].some((value) => value?.trim())
	);

	let preview = $state(false);
	const issue = $derived(recruitingIssue(details));

	function update(value: defs.Recruiting) {
		details = { ...details, config: { ...details.config, recruiting: { ...call, ...value } } };
	}

	function policy(joinPolicy: string) {
		if (joinPolicy === 'approval' && !fields.length) update({ fields: defaults });
		details = { ...details, joinPolicy };
	}

	function changeFields(fields: defs.Field[]) {
		update({ fields });
		const config = details.config;

		if (config?.sheetMappings)
			config.sheetMappings = config.sheetMappings.filter(({ question }) =>
				fields.some((field) => field.id === question)
			);
	}

	function localTime(iso?: string) {
		if (!iso) return '';
		const date = new Date(iso);

		return new Date(date.getTime() - date.getTimezoneOffset() * 60000).toISOString().slice(0, 16);
	}
</script>

<section class="recruiting" aria-label="Recruiting and the join form">
	<fieldset class="m-fieldset__root">
		<legend class="m-fieldset__legend">Who can join</legend>
		<div class="m-radio__root m-radio__root--variant_cards">
			{#each policies as [value, label, hint] (value)}
				<label class="m-radio__item m-radio__item--variant_cards">
					<input
						class="m-radio__control m-radio__control--variant_cards"
						type="radio"
						name={id}
						checked={details.joinPolicy === value}
						onchange={() => policy(value)}
					/>
					<span class="m-radio__text m-radio__text--variant_cards"
						><span class="m-radio__label m-radio__label--variant_cards">{label}</span><span
							class="m-radio__description">{hint}</span
						></span
					>
				</label>
			{/each}
		</div>
	</fieldset>
	{#snippet titleField()}
		<label class="m-field__root"
			><span class="m-field__label">Recruiting title</span>
			<span class="m-input__root"
				><input
					class="m-input__control"
					maxlength="240"
					value={call.title ?? ''}
					oninput={(e) => update({ title: e.currentTarget.value || undefined })}
				/></span
			></label
		>
	{/snippet}
	{#snippet noticeField()}
		<label class="m-field__root"
			><span class="m-field__label">Public notice</span>
			<span class="m-textarea__root"
				><textarea
					class="m-textarea__control"
					rows="4"
					maxlength="3000"
					value={call.notice ?? ''}
					oninput={(e) => update({ notice: e.currentTarget.value || undefined })}></textarea></span
			></label
		>
	{/snippet}
	{#snippet closeField()}
		<label class="m-field__root"
			><span class="m-field__label">Closes at (local time)</span><span class="m-input__root"
				><input
					class="m-input__control"
					type="datetime-local"
					value={localTime(call.closesAt)}
					onchange={(e) =>
						update({
							closesAt: e.currentTarget.value
								? new Date(e.currentTarget.value).toISOString()
								: undefined
						})}
				/></span
			></label
		>
	{/snippet}
	{#snippet seatsField()}
		<label class="m-field__root"
			><span class="m-field__label">Player seats</span><span class="m-input__root"
				><input
					class="m-input__control"
					type="number"
					min="0"
					max="100"
					placeholder="No limit"
					value={call.seats ?? ''}
					oninput={(e) =>
						update({ seats: e.currentTarget.value ? e.currentTarget.valueAsNumber : undefined })}
				/></span
			></label
		>
	{/snippet}
	{#if inviteOnly}
		<details class="announcement">
			<summary
				>Recruiting announcement
				<span class="m-field__help">{hasAnnouncement ? 'Set' : 'Not set'}</span></summary
			>
			<div class="announcement-fields">
				{@render titleField()}
				{@render noticeField()}
				{@render closeField()}
			</div>
		</details>
		<div class="pair">{@render seatsField()}</div>
	{:else}
		{@render titleField()}
		{@render noticeField()}
		<div class="pair">
			{@render closeField()}
			{@render seatsField()}
		</div>
	{/if}
	<p class="m-field__help">Pending invitations reserve seats.</p>
	{#if details.joinPolicy === 'approval' || fields.length}
		<div class="row">
			<h3>Application fields</h3>
			<button
				class="m-button m-button--variant_text m-button--size_sm"
				type="button"
				aria-expanded={preview}
				onclick={() => (preview = !preview)}
				><span class="m-icon" aria-hidden="true">visibility</span>{preview
					? 'Close preview'
					: 'Preview the form'}</button
			>
		</div>
		<p class="m-field__help">
			Questions are public. The World owner can read answers. Other reviewers need the player’s
			permission.
		</p>
		{#if preview}
			<fieldset class="preview" disabled>
				<legend class="m-fieldset__legend">Form preview</legend>
				{#each applicationSteps(fields) as step (step.title)}
					<h4>{step.title}</h4>
					{#each step.fields as field (field.id)}<ApplicationField {field} />{/each}
				{/each}
			</fieldset>
		{:else}
			<FieldEditor {fields} change={changeFields} />
		{/if}
	{/if}
	{#if issue}<p role="alert" class="m-field__help" data-tone="danger">{issue}</p>{/if}
</section>

<style>
	.recruiting,
	.preview,
	.pair {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 16px;
		overflow-wrap: anywhere;
	}
	.pair {
		grid-template-columns: repeat(auto-fit, minmax(min(215px, 100%), 1fr));
	}
	h3,
	h4 {
		font: 600 16px/22px var(--font-ui);
	}
	.row {
		display: flex;
		align-items: center;
		gap: 8px;
		justify-content: space-between;
		flex-wrap: wrap;
	}
	.preview {
		padding: 16px;
		border: 1px solid var(--line);
		border-radius: var(--radius-md);
		background: var(--surface-raised);
	}
	.announcement {
		padding: 12px 16px;
		border: 1px solid var(--line);
		border-radius: var(--radius-md);
		background: var(--surface-raised);
	}
	.announcement > summary {
		cursor: pointer;
		font-weight: 600;
	}
	.announcement[open] > summary {
		margin-bottom: 16px;
	}
	.announcement-fields {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 16px;
	}
</style>
