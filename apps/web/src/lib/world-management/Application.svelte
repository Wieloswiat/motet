<script lang="ts">
	import { resolve } from '$app/paths';
	import { tick, untrack } from 'svelte';
	import type {
		at_motet_pilot_applications as api,
		at_motet_pilot_worlddefs as defs
	} from '@motet/lexicons';
	import { byteLength } from '#lib/text.js';
	import { applicationSteps } from './recruiting.js';
	import { sheetMappings } from './sheet.js';
	import CharacterForm from '../../routes/characters/CharacterForm.svelte';
	import type { Action } from './Applications.svelte';
	import { guardProse } from '#lib/member-play/leave.js';
	import ApplicationField, { answerIssue, trimAnswer } from './ApplicationField.svelte';
	import ApplicationAnswers from './ApplicationAnswers.svelte';
	import PublicCardPicker from '#lib/components/PublicCardPicker.svelte';

	let {
		result,
		player,
		actor,
		archived,
		conflict,
		uncertain = false,
		suspended = false,
		send
	}: {
		result: api.ApplicationsOutput;
		player: string;
		actor: string;
		archived: boolean;
		conflict?: boolean;
		uncertain?: boolean;
		suspended?: boolean;
		send: (body: Action) => void;
	} = $props();

	const config = $derived(result.details.config);
	const call = $derived(config?.recruiting);
	const closed = $derived(archived || result.closed);
	const expired = $derived(!!call?.closesAt && Date.parse(call.closesAt) <= Date.now());

	// Only the deadline can be reopened by asking for changes; full seats or an invite policy cannot.
	const intakeClosed = $derived(
		!archived &&
			result.closed &&
			result.joinPolicy === 'approval' &&
			expired &&
			result.remaining !== 0
	);

	const expectations = $derived([
		['schedule', 'Pace', config?.pace],
		['edit_note', 'Posts', config?.postLength],
		['gavel', 'Table rules', config?.rules],
		['theater_comedy', 'In the story', config?.content?.join(', ')],
		['visibility_off', 'Off screen', config?.offScreen?.join(', ')],
		['block', 'Never', config?.never?.join(', ')]
	]);

	const existing = $derived(result.applications[0]);
	const pending = $derived(existing?.status === 'pending' || existing?.status === 'revise');
	const joining = $derived(result.joinPolicy === 'open');

	const previous = $derived(
		existing?.status === 'accepted'
			? 'Previously approved'
			: existing?.status === 'withdrawn'
				? 'Application withdrawn'
				: existing?.status === 'declined'
					? 'Application declined'
					: existing?.status === 'revise'
						? 'Changes requested'
						: 'Awaiting review'
	);

	const fields = $derived(call?.fields ?? []);
	const pitch = $derived(fields.find((f) => f.id === 'pitch' && f.kind === 'long'));
	const params = $derived({ world: encodeURIComponent(result.world) });

	const sections = $derived([...applicationSteps(fields), { title: 'Review', fields: [] }]);

	let editing = $state(false);
	let withdrawing = $state(false);
	let agreed = $state(false);
	let sharedWith = $state<string>();
	let keepDraft = $state(false);
	let creating = $state(false);
	let discarding = $state(false);
	let step = $state(0);
	let validate = $state(false);
	let heading = $state<HTMLHeadingElement>();
	let changed = $state(false);

	export function hasAnswers() {
		return changed || keepDraft || !!sharedWith;
	}

	const confirmLeave = guardProse(() => hasAnswers() || uncertain);

	// Never put an earlier answer under a replacement question, even if its ID was reused.
	function initialAnswers() {
		return fields.map((field) => {
			const old = existing?.fields?.find(({ id }) => id === field.id);

			const keep =
				old?.kind === field.kind &&
				old?.label === field.label &&
				old?.hint === field.hint &&
				old?.multiple === field.multiple &&
				JSON.stringify(old?.options) === JSON.stringify(field.options);

			const value = keep ? existing?.answers?.find(({ id }) => id === field.id)?.value : undefined;

			return { id: field.id, value: value ?? [] };
		});
	}

	let draft = $state<defs.Answer[]>(untrack(initialAnswers));

	const answers = $derived(
		draft.flatMap((answer) => {
			const value = answer.value.map(trimAnswer).filter(Boolean);

			return value.length ? [{ id: answer.id, value }] : [];
		})
	);

	const size = $derived(
		answers.reduce((total, answer) => total + byteLength(answer.value.join('')), 0)
	);

	const last = $derived(step === sections.length - 1);

	const copies = $derived(
		sheetMappings(config).flatMap(({ question, target }) => {
			const source = fields.find(({ id }) => id === question);

			const label =
				target === 'summary'
					? 'Summary'
					: config?.sheetFields?.find(({ id }) => id === target)?.label;

			return source && label && answers.some(({ id }) => id === question)
				? [`${source.label} → ${label}`]
				: [];
		})
	);

	function value(field: defs.Field) {
		return draft.find(({ id }) => id === field.id)?.value ?? [];
	}

	function change(field: defs.Field, value: string[]) {
		changed = true;
		draft = draft.map((answer) => (answer.id === field.id ? { id: field.id, value } : answer));
	}

	async function show(index: number) {
		step = index;
		sharedWith = undefined;
		keepDraft = false;
		validate = false;
		await tick();
		heading?.focus();
	}

	function submit(event: SubmitEvent) {
		event.preventDefault();
		validate = true;

		if (!agreed || closed) return;

		if (joining) {
			send({ action: 'join', revision: result.revision });

			return;
		}

		if (
			sections[step].fields.some((field) => answerIssue(field, value(field))) ||
			(last && size > 8192)
		)
			return;

		if (!last) {
			void show(step + 1);

			return;
		}

		send({
			action: 'submit',
			revision: result.revision,
			version: existing?.version,
			answers,
			keepDraft: keepDraft || undefined,
			reviewRevision: sharedWith === result.reviewRevision ? sharedWith : undefined
		});
	}
</script>

{#snippet members()}
	<a class="m-button m-button--variant_text" href={resolve('/w/[world]/members', params)}
		>Check invitations</a
	>
{/snippet}

{#snippet refresh()}
	<button
		class="m-button m-button--variant_text"
		type="button"
		onclick={() => {
			if (confirmLeave()) send({ action: 'status' });
		}}><span class="m-icon" aria-hidden="true">refresh</span>Refresh status</button
	>
{/snippet}

{#if result.member && creating && result.draft && existing?.status === 'accepted'}
	<CharacterForm
		player={{ did: actor, handle: player }}
		context={{ world: result.world }}
		worldName={result.details.displayName}
		application={{ draft: result.draft, version: existing.version }}
		{archived}
		{suspended}
		onback={() => send({ action: 'status' })}
	/>
{:else if suspended}
	<p>Keep this tab open to preserve your changes.</p>
{:else if conflict && (editing || hasAnswers())}
	<h2>Your draft</h2>
	<ApplicationAnswers {player} {fields} {answers} />
{:else if result.member}
	<div class="pane m-pad m-ornamented">
		<span class="m-flag m-flag--kind_done"
			><span class="m-icon" aria-hidden="true">check_circle</span>Member</span
		>
		<h2 tabindex="-1">You’re a member of this World.</h2>
		{#if result.draft && existing?.status === 'accepted'}
			<div class="draft">
				<h3>Character draft · <bdi>{result.draft.name}</bdi></h3>
				<p>Only you can see this draft.</p>
				<div class="actions">
					{#if discarding}
						<p>Discard this draft? Your membership and public cards won’t change.</p>
						<button
							class="m-button m-button--variant_outline m-button--tone_danger"
							type="button"
							onclick={() => send({ action: 'discardDraft', version: existing.version })}
							>Confirm discard</button
						>
						<button
							class="m-button m-button--variant_text"
							type="button"
							onclick={() => (discarding = false)}>Cancel</button
						>
					{:else}
						{#if !archived}<button
								class="m-button m-button--variant_filled"
								type="button"
								onclick={() => (creating = true)}>Review character draft</button
							>{/if}
						<button
							class="m-button m-button--variant_text"
							type="button"
							onclick={() => (discarding = true)}>Discard draft</button
						>
					{/if}
				</div>
			</div>
		{/if}
		{#if existing?.status === 'accepted'}{@render refresh()}{/if}
		{#if result.reviewer}
			<button
				class="m-button m-button--variant_tonal"
				type="button"
				onclick={() => send({ action: 'list' })}
			>
				<span class="m-icon" aria-hidden="true">how_to_reg</span>Review applications
			</button>
		{/if}
		<a class="m-button m-button--variant_filled" href={resolve('/w/[world]/play', params)}
			>Go to scenes</a
		>
		<a
			class="m-button m-button--variant_text"
			data-sveltekit-preload-data="false"
			href={resolve('/w/[world]/characters?show=mine', params)}>Your characters here</a
		>
	</div>
{:else if (existing && !editing) || closed || result.invited}
	<div class="pane m-pad m-ornamented">
		{#if existing}
			{#if existing.status === 'pending'}<span class="m-flag m-flag--kind_done"
					><span class="m-icon m-icon--sm" aria-hidden="true">check_circle</span>Application sent</span
				>{/if}
			<h2>{previous}</h2>
			{#if existing.note}<div>
					<h3>Application feedback</h3>
					<p dir="auto">{existing.note}</p>
				</div>{/if}
			{#if pending}
				{#if existing.revision !== result.revision}<p>
						The form, character sheet or rules changed.
						{#if intakeClosed}
							You can resubmit if changes are requested.
						{:else if !closed}
							Check the changes and resubmit for approval.
						{/if}
					</p>{:else if !archived && existing.status === 'pending'}{#if intakeClosed}<p>
							You can resubmit if changes are requested.
						</p>{:else}<p>Return here to check the decision.</p>{/if}{/if}
				<details>
					<summary>What you sent</summary><ApplicationAnswers
						{player}
						fields={existing.fields}
						answers={existing.answers}
					/>
				</details>
			{/if}
		{/if}
		{#if archived}
			<p>This World is archived.</p>
			{#if changed}
				<details open>
					<summary>Your draft</summary>
					<ApplicationAnswers {player} {fields} {answers} />
				</details>
			{/if}
		{/if}
		{#if result.invited}
			<p>You already have an invitation to this World.</p>
			{@render members()}
		{:else if !archived && result.closed}
			<p>
				{result.joinPolicy === 'invite'
					? 'This World is invitation only.'
					: result.remaining === 0
						? 'All seats are taken.'
						: result.joinPolicy === 'approval'
							? 'Applications are closed.'
							: 'Joining is closed.'}
			</p>
			{@render members()}
		{/if}
		{#if pending}<a class="m-button m-button--variant_text m-button--size_sm" href={resolve('/')}
				>Back to Motet</a
			>{/if}
		<div class="actions">
			{#if withdrawing}
				<p>Withdraw this application? Your answers will no longer be available for review.</p>
				<button
					class="m-button m-button--variant_outline m-button--tone_danger"
					type="button"
					onclick={() => {
						if (confirmLeave()) send({ action: 'withdraw', version: existing.version });
					}}>Confirm withdrawal</button
				>
				<button
					class="m-button m-button--variant_text"
					type="button"
					onclick={() => (withdrawing = false)}>Keep application</button
				>
			{:else}
				{@render refresh()}
				{#if !closed && !result.invited}
					<button
						class="m-button m-button--variant_tonal"
						type="button"
						onclick={() => {
							editing = true;
							void show(0);
						}}>{joining ? 'Join World' : pending ? 'Edit application' : 'Apply again'}</button
					>
				{/if}
				{#if pending}
					<button
						class="m-button m-button--variant_text m-button--tone_danger"
						type="button"
						onclick={() => (withdrawing = true)}>Withdraw application</button
					>
				{/if}
			{/if}
		</div>
	</div>
{:else}
	{#if !joining}
		<div class="m-steps__root">
			<ol class="m-steps__list">
				{#each sections as section, i (section.title)}
					<li
						class="m-steps__step"
						data-state={i === step ? 'current' : i < step ? 'complete' : 'upcoming'}
						aria-current={i === step ? 'step' : undefined}
					>
						<button
							class="m-steps__marker"
							aria-label="Step {i + 1}: {section.title}"
							type="button"
							disabled={i >= step}
							onclick={() => show(i)}
						>
							{#if i < step}<span class="m-icon" aria-hidden="true">check</span>{:else}{i + 1}{/if}
						</button>
						<span class="m-steps__text"><span class="m-steps__title">{section.title}</span></span>
					</li>
				{/each}
			</ol>
		</div>
	{/if}
	<form
		class="pane m-ornamented m-pad"
		method="post"
		autocomplete="off"
		onsubmit={submit}
		novalidate
	>
		<h2 bind:this={heading} tabindex="-1">
			{sections[step].title === 'Character' ? 'Your character' : sections[step].title}
		</h2>
		{#if step === 0}
			{#if call?.title}<h3 dir="auto">{call.title}</h3>{/if}
			{#if call?.notice}<p dir="auto">{call.notice}</p>{/if}
			{#if call?.closesAt || result.remaining !== undefined}
				<div class="actions m-field__help">
					{#if result.remaining !== undefined}<span
							>{result.remaining} {result.remaining === 1 ? 'seat' : 'seats'} open</span
						>{/if}
					{#if call?.closesAt}<span>Closes {new Date(call.closesAt).toLocaleString()}</span>{/if}
				</div>
			{/if}
			<ul>
				{#each expectations as [icon, label, text] (label)}
					{#if text}<li>
							<span class="m-icon" aria-hidden="true">{icon}</span>
							<p><strong>{label}:</strong> <bdi>{text}</bdi></p>
						</li>{/if}
				{/each}
			</ul>
			{#if config?.rules}<a
					class="m-button m-button--variant_text m-button--size_sm"
					href={resolve('/w/[world]', params)}>Read the full table rules</a
				>{/if}
			<label class="m-checkbox__root"
				><input class="m-checkbox__control" type="checkbox" bind:checked={agreed} required /><span
					class="m-checkbox__text"
					><span class="m-checkbox__label"
						>{expectations.some(([, , text]) => text)
							? 'I’ve read the World’s rules and content lines.'
							: 'I understand that no table rules or content lines are listed.'}</span
					></span
				></label
			>
			{#if existing?.status === 'revise'}<p>
					<strong>Requested changes: </strong>{existing.note}
				</p>{/if}
		{/if}
		{#if !joining}
			{#each sections[step].fields as field (field.id)}
				{#if field.id === 'name' && !value(field)[0]}
					<PublicCardPicker
						{actor}
						label={`Copy ${pitch && !value(pitch)[0] ? 'name and summary' : 'name'} from a public character`}
						choose={({ name, summary }) => {
							change(field, [name]);
							if (summary && pitch && !value(pitch)[0]) change(pitch, [summary]);
						}}
					/>
				{/if}
				<ApplicationField
					{field}
					value={value(field)}
					change={(v) => change(field, v)}
					{validate}
				/>
			{/each}
			{#if last}
				<ApplicationAnswers {fields} {answers} {player} />
				<label class="m-checkbox__root">
					<input class="m-checkbox__control" type="checkbox" bind:checked={keepDraft} />
					<span class="m-checkbox__text">
						<span class="m-checkbox__label">Keep a private character draft if I’m accepted.</span>
						<span class="m-field__help"
							>Copy the character name{#each copies as copy, i (i)}, <bdi>{copy}</bdi>{/each}. You
							decide whether to publish. You lose the draft if you leave or are removed.</span
						>
					</span>
				</label>
				{#if result.reviewRevision && !conflict}
					<label class="m-checkbox__root">
						<input
							class="m-checkbox__control"
							type="checkbox"
							checked={sharedWith === result.reviewRevision}
							onchange={(event) =>
								(sharedWith = event.currentTarget.checked ? result.reviewRevision : undefined)}
						/>
						<span class="m-checkbox__text">
							<span class="m-checkbox__label"
								>Let the World’s current reviewers also read and decide on this application.</span
							>
							<span class="m-field__help">Leave unchecked for the World owner only.</span>
						</span>
					</label>
				{:else if !conflict}
					<div class="privacy m-field__help">
						<span class="m-icon" aria-hidden="true">lock</span>
						<span>Only the World owner can review your application.</span>
					</div>
				{/if}
			{/if}
			{#if size > 8192}<p role="alert">
					Shorten your answers. Together they use {size} of 8,192 bytes.
				</p>{/if}
		{/if}
		<div class="actions foot">
			{#if step > 0}
				<button class="m-button m-button--variant_text" type="button" onclick={() => show(step - 1)}
					><span class="m-icon" aria-hidden="true">arrow_back</span>Back</button
				>
			{:else if editing}
				<button
					class="m-button m-button--variant_text"
					type="button"
					onclick={() => {
						if (confirmLeave()) {
							editing = false;
							changed = false;
							draft = initialAnswers();
							agreed = false;
						}
					}}>Cancel</button
				>
			{/if}
			<button
				class="m-button m-button--variant_filled"
				type="submit"
				disabled={!agreed || (!joining && last && size > 8192)}
			>
				{#if joining}Join World{:else if last}<span class="m-icon" aria-hidden="true">send</span
					>Send application{:else}{sections[step + 1].title}<span class="m-icon" aria-hidden="true"
						>arrow_forward</span
					>{/if}
			</button>
		</div>
	</form>
{/if}

<style>
	.pane {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 20px;
		background: var(--surface-raised);
		border: var(--border-width, 1px) solid var(--frame-line, var(--line));
		border-radius: var(--frame-radius, var(--radius-lg));
		box-shadow: var(--elevation-1), var(--edge-light);
	}
	.pane > button,
	.pane > a,
	.pane > .m-flag {
		justify-self: start;
	}
	.m-steps__marker:enabled::before {
		content: '';
		position: absolute;
		inset: 0;
	}
	.m-steps__marker:enabled,
	summary {
		cursor: pointer;
	}
	h2 {
		font: var(--display-weight) calc(26px * var(--display-adjust, 1))/1.15 var(--font-display);
		letter-spacing: var(--display-tracking);
		text-transform: var(--display-case);
	}
	p {
		white-space: pre-wrap;
		font: 16px/1.55 var(--font-reading);
	}
	.draft {
		display: grid;
		gap: 12px;
		padding-block: 20px;
		border-block: 1px solid var(--line);
	}
	.privacy,
	ul li {
		display: grid;
		grid-template-columns: 24px minmax(0, 1fr);
		align-items: start;
		gap: 12px;
	}
	ul {
		display: grid;
		gap: 12px;
	}
	ul:empty {
		display: none;
	}
	.actions {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 12px;
	}
	.foot {
		padding-top: 16px;
		border-top: 1px solid var(--line);
	}
	.foot button[type='submit'] {
		margin-inline-start: auto;
	}
</style>
