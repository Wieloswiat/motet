<script module lang="ts">
	import type { at_motet_pilot_worlddefs as defs } from '@motet/lexicons';
	import ApplicationField, { invalidText } from './ApplicationField.svelte';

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

	const kinds = [
		['short', 'Short text'],
		['long', 'Long text'],
		['choice', 'Choice'],
		['number', 'Number']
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
			fields: call.fields?.map((field) => ({
				...field,
				label: field.label.trim(),
				hint: field.hint?.trim() || undefined,
				options: field.options?.map((option) => option.trim())
			}))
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

		for (const field of call.fields ?? []) {
			if (!field.label || invalidText(field.label, 160))
				return 'Give every question a label up to 160 bytes.';

			if (invalidText(field.hint ?? '', 320))
				return `Use up to 320 bytes of help for “${field.label}”.`;

			if (
				field.limit !== undefined &&
				(!Number.isInteger(field.limit) || field.limit < 1 || field.limit > 600)
			)
				return `Choose a word limit between 1 and 600 for “${field.label}”.`;

			if (field.kind === 'choice') {
				const options = field.options ?? [];

				if (
					options.length < 1 ||
					new Set(options.map((v) => v.replace(/[A-Z]/g, (c) => c.toLowerCase()))).size !==
						options.length ||
					options.some((option) => !option || invalidText(option, 96))
				)
					return `Give “${field.label}” distinct options up to 96 bytes each.`;
			}
		}

		return '';
	}
</script>

<script lang="ts">
	import { applicationSteps } from './recruiting.js';
	import LocalSwitch from '#lib/components/LocalSwitch.svelte';

	let { details = $bindable() }: { details: defs.Details } = $props();
	const id = $props.id();
	const call = $derived(details.config?.recruiting ?? {});
	const fields = $derived(call.fields ?? []);
	const inviteOnly = $derived(details.joinPolicy === 'invite');

	const hasAnnouncement = $derived(
		[call.title, call.notice, call.closesAt].some((value) => value?.trim())
	);

	let selected = $state('');
	let preview = $state(false);
	const issue = $derived(recruitingIssue(details));

	function update(value: defs.Recruiting) {
		details = { ...details, config: { ...details.config, recruiting: { ...call, ...value } } };
	}

	function policy(joinPolicy: string) {
		if (joinPolicy === 'approval' && !fields.length) update({ fields: defaults });
		details = { ...details, joinPolicy };
	}

	function edit(field: defs.Field) {
		update({ fields: fields.map((item) => (item.id === field.id ? field : item)) });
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
		update({ fields: next });
	}

	function add() {
		selected = `q${crypto.randomUUID().replaceAll('-', '')}`;
		update({ fields: [...fields, { id: selected, kind: 'short', label: '', required: false }] });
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
								<span class="m-icon" aria-hidden="true">{open ? 'expand_less' : 'expand_more'}</span
								>
								<span
									><strong>{field.label || 'New question'}</strong><span class="m-field__help"
										>{kinds.find(([kind]) => kind === field.kind)?.[1]}{fixed
											? ' · Built in'
											: ''}</span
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
										><span class="m-field__label">Question</span><span class="m-input__root"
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
												oninput={(e) =>
													edit({ ...field, hint: e.currentTarget.value || undefined })}
											/></span
										></label
									>
								</div>
								{#if field.id !== 'name'}
									<fieldset class="m-fieldset__root">
										<legend class="m-fieldset__legend">Answer</legend>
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
												label="Applicants can pick more than one"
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
											onclick={() => update({ fields: fields.toSpliced(i, 1) })}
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
				disabled={fields.length >= 12}
				onclick={add}><span class="m-icon" aria-hidden="true">add</span>Add a field</button
			>
		{/if}
	{/if}
	{#if issue}<p role="alert" class="m-field__help" data-tone="danger">{issue}</p>{/if}
</section>

<style>
	.recruiting,
	.preview,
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
	h3,
	h4 {
		font: 600 16px/22px var(--font-ui);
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
	.fbox,
	.preview {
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
	.fedit,
	.preview {
		padding: 16px;
	}
	.fedit {
		border-top: 1px solid var(--line);
	}
	.recruiting > button,
	.options > button {
		justify-self: start;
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
