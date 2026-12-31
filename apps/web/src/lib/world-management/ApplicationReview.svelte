<script lang="ts">
	import type {
		at_motet_pilot_applications as api,
		at_motet_pilot_worlddefs as defs
	} from '@motet/lexicons';
	import { tick, untrack } from 'svelte';
	import { byteLength } from '#lib/text.js';
	import type { Action, Decision } from './Applications.svelte';
	import { invalidText } from './ApplicationField.svelte';
	import ApplicationAnswers from './ApplicationAnswers.svelte';

	let {
		result,
		send,
		archived,
		staged = $bindable(),
		canLeave
	}: {
		result: api.ApplicationsOutput;
		send: (input: Action) => void;
		archived: boolean;
		staged?: Decision;
		canLeave: () => boolean;
	} = $props();

	let selected = $state(untrack(() => staged?.member));
	let query = $state('');
	let filter = $state('');
	let detail = $state<HTMLElement>();
	let search = $state<HTMLInputElement>();

	const filters = $derived([
		{ status: '', label: 'All', count: result.applications.length },
		{
			status: 'pending',
			label: 'Pending',
			count: result.applications.filter((app) => app.status === 'pending').length
		},
		{
			status: 'revise',
			label: 'Changes requested',
			count: result.applications.filter((app) => app.status === 'revise').length
		}
	]);

	const term = $derived(query.trim().normalize().toLowerCase());

	const visible = $derived(
		result.applications.filter(
			(app) =>
				(!filter || app.status === filter) &&
				(!term ||
					name(app).normalize().toLowerCase().includes(term) ||
					app.member.toLowerCase().includes(term))
		)
	);

	const current = $derived(visible.find((app) => app.member === selected) ?? visible[0]);
	const position = $derived(visible.indexOf(current));

	const approvalsClosed = $derived(
		archived || result.closed || result.remaining === 0 || result.joinPolicy !== 'approval'
	);

	const expired = $derived(
		!!result.details.config?.recruiting?.closesAt &&
			Date.parse(result.details.config.recruiting.closesAt) <= Date.now()
	);

	// Pending applications cannot edit after the deadline unless asked for changes.
	const intakeClosed = $derived(!approvalsClosed && current?.status === 'pending' && expired);

	const action = $derived(staged?.action);
	const actionBlocked = $derived(archived && action !== 'decline');
	const note = $derived(staged?.note.trim() ?? '');
	const badNote = $derived(invalidText(note, 1000, true));

	function name(app: defs.Application) {
		return app.answers?.find((answer) => answer.id === 'name')?.value[0] ?? app.member;
	}

	async function select(app: defs.Application) {
		if (app !== current) {
			if (!canLeave()) return;
			staged = undefined;
			selected = app.member;
		}

		await tick();
		detail?.focus({ preventScroll: true });
		detail?.scrollIntoView({ block: 'start' });
	}

	function stage(action: Decision['action']) {
		staged = { action, member: current.member, version: current.version, note: '' };
	}

	function decide() {
		if (
			!staged ||
			staged.member !== current.member ||
			staged.version !== current.version ||
			actionBlocked ||
			badNote ||
			(action === 'revise' && !note)
		)
			return;
		send({
			...staged,
			revision: action === 'accept' ? result.revision : undefined,
			note: note || undefined
		});
	}
</script>

{#if result.remaining !== undefined || approvalsClosed}
	<div class="row">
		{#if result.remaining !== undefined}
			<strong class="m-chip m-chip--kind_fact">
				<span class="m-icon" aria-hidden="true">event_seat</span>
				{result.remaining === 0
					? 'No seats left'
					: `${result.remaining} ${result.remaining === 1 ? 'seat' : 'seats'} left`}
			</strong>
		{/if}
		{#if approvalsClosed}<p>Approvals are closed.</p>
		{:else if result.remaining !== undefined}<p class="m-field__help">
				Invitations reserve seats. Applications don’t.
			</p>{/if}
	</div>
{/if}
{#if result.applications.length}
	<div class="row">
		<div class="m-input__root">
			<span class="m-input__addon" data-side="start"
				><span class="m-icon" aria-hidden="true">search</span></span
			>
			<input
				class="m-input__control"
				type="search"
				aria-label="Find an application on this page"
				placeholder="Character name or player DID"
				autocomplete="off"
				autocorrect="off"
				spellcheck="false"
				maxlength="640"
				bind:this={search}
				bind:value={query}
				disabled={!!staged}
			/>
		</div>
		<div role="group" aria-label="Applications on this page" class="row">
			{#each filters as item (item.status)}
				<button
					class="m-chip m-chip--kind_filter"
					type="button"
					aria-pressed={filter === item.status}
					disabled={!!staged}
					onclick={() => (filter = item.status)}>{item.label} · {item.count}</button
				>
			{/each}
		</div>
	</div>
	<p class="m-field__help">
		Search and counts cover this page. Approved and declined applications leave the list.
	</p>
{/if}
{#if current}
	<div class="layout">
		<div class="queue">
			{#each visible as app (app.member)}
				<button
					class="appitem"
					type="button"
					aria-current={current === app}
					onclick={() => select(app)}
				>
					<span class="m-avatar m-avatar--kind_character m-avatar--size_md" aria-hidden="true"
						>{[...name(app)][0]?.toUpperCase()}</span
					><strong dir="auto">{name(app)}</strong>
					<span class="m-field__help"
						>{app.status === 'pending' ? 'Awaiting review' : 'Changes requested'} ·
						<time datetime={app.updatedAt}>{new Date(app.updatedAt).toLocaleDateString()}</time
						></span
					>
				</button>
			{/each}
		</div>
		<section class="detail" aria-label="Selected application" bind:this={detail} tabindex="-1">
			{#if visible.length > 1}
				<div class="row">
					<button
						type="button"
						class="m-button m-button--variant_text m-button--size_sm"
						disabled={!position}
						onclick={() => select(visible[position - 1])}>Previous</button
					>
					<span class="m-meta" aria-live="polite">{position + 1} of {visible.length}</span>
					<button
						type="button"
						class="m-button m-button--variant_text m-button--size_sm"
						disabled={position === visible.length - 1}
						onclick={() => select(visible[position + 1])}>Next</button
					>
				</div>
			{/if}
			<ApplicationAnswers
				player={current.member}
				fields={current.fields}
				answers={current.answers}
			/>
			<p class="m-field__help">
				<span class="m-icon" aria-hidden="true">lock</span>
				{result.reviewer
					? 'This player shared their application with the World owner and reviewers.'
					: 'Reviewers can only see applications shared with them.'}
			</p>
			{#if current.note}<p class="note"><strong>Feedback: </strong>{current.note}</p>{/if}
			{#if current.revision !== result.revision}
				<p>
					The form, character sheet or rules changed.
					{#if intakeClosed}
						Ask for changes so the player can resubmit.
					{:else if !approvalsClosed}
						The player must resubmit before you can approve.
					{/if}
				</p>
			{:else if intakeClosed}
				<p>Applications are closed. You can still review this one.</p>
			{/if}
			{#if !staged}
				<div class="row">
					{#if !archived && current.status === 'pending'}
						{#if !approvalsClosed && current.revision === result.revision}
							<button
								type="button"
								class="m-button m-button--variant_filled"
								onclick={() => stage('accept')}
								><span class="m-icon" aria-hidden="true">check</span>Approve</button
							>
						{/if}
						<button
							type="button"
							class="m-button m-button--variant_tonal"
							onclick={() => stage('revise')}
							><span class="m-icon" aria-hidden="true">edit_note</span>Ask for changes</button
						>
					{/if}
					<button
						type="button"
						class="m-button m-button--variant_text m-button--tone_danger"
						onclick={() => stage('decline')}>Decline</button
					>
				</div>
			{:else}
				<p>
					Reviewing <strong><bdi>{name(current)}</bdi></strong
					>{#if name(current) !== current.member}
						· <bdi>{current.member}</bdi>{/if}
				</p>
				{#if action === 'accept'}
					<p>Add this player to the World? They’ll still need a place in a scene’s cast to post.</p>
				{:else}
					<label class="m-field__root"
						><span class="m-field__label"
							>{action === 'revise'
								? 'What should change?'
								: 'Note for this player (optional)'}</span
						>
						<span class="m-textarea__root">
							<textarea
								class="m-textarea__control"
								bind:value={staged.note}
								spellcheck="false"
								{...{ autocorrect: 'off' }}
								rows="4"
								maxlength="1000"
								autocomplete="off"
								required={action === 'revise'}
								aria-invalid={badNote}></textarea>
							<span class="m-textarea__footer"
								><span class="m-textarea__counter" data-state={badNote ? 'over' : 'ok'}
									>{byteLength(note)} / 1000 bytes</span
								></span
							>
						</span></label
					>
				{/if}
				<div class="row">
					<button
						type="button"
						class="m-button m-button--variant_filled"
						disabled={actionBlocked || badNote || (action === 'revise' && !note)}
						onclick={decide}
						>{action === 'accept'
							? 'Confirm approval'
							: action === 'revise'
								? 'Send request'
								: 'Confirm decline'}</button
					>
					<button
						type="button"
						class="m-button m-button--variant_text"
						onclick={() => (staged = undefined)}>Cancel</button
					>
				</div>
			{/if}
			{#if !staged}<button
					type="button"
					class="m-button m-button--variant_text m-button--size_sm"
					onclick={() => search?.focus()}>Back to applications</button
				>{/if}
		</section>
	</div>
{:else if result.applications.length}
	<div class="row">
		<p role="status">No matches on this page.</p>
		<button
			type="button"
			class="m-button m-button--variant_text"
			onclick={() => {
				query = '';
				filter = '';
				search?.focus();
			}}>Clear filters</button
		>
	</div>
{:else}
	<p>No applications to review.</p>
{/if}
<div class="row">
	<button
		type="button"
		class="m-button m-button--variant_text"
		onclick={() => {
			if (canLeave()) send({ action: 'list' });
		}}><span class="m-icon" aria-hidden="true">refresh</span>Refresh applications</button
	>
	{#if result.cursor}
		<button
			class="m-button m-button--variant_outline"
			type="button"
			onclick={() => {
				if (canLeave()) send({ action: 'list', cursor: result.cursor });
			}}>Next applications<span class="m-icon" aria-hidden="true">arrow_forward</span></button
		>
	{/if}
</div>

<style>
	.m-input__root {
		flex: 1 1 270px;
		min-width: 0;
	}
	.layout {
		display: flex;
		flex-wrap: wrap;
		gap: 18px;
		align-items: start;
	}
	.queue {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 4px;
		flex: 1 1 240px;
		min-width: 0;
		max-height: 55vh;
		overflow-y: auto;
	}
	.appitem {
		display: grid;
		grid-template-columns: 40px minmax(0, 1fr);
		align-items: center;
		gap: 2px 12px;
		padding: 10px;
		border-radius: var(--radius-md);
		text-align: start;
		cursor: pointer;
	}
	.appitem:hover {
		background: var(--surface-quiet);
	}
	.appitem[aria-current='true'] {
		background: var(--accent-soft);
		color: var(--on-accent-soft);
	}
	.m-avatar {
		grid-row: span 2;
	}
	.detail {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 14px;
		min-width: 0;
		flex: 999 1 420px;
		scroll-margin-top: 72px;
	}
	.detail .row {
		border-top: 1px solid var(--line);
		padding-top: 12px;
	}
	.detail .row .m-button--tone_danger {
		margin-inline-start: auto;
	}
	.note {
		white-space: pre-wrap;
	}
	.row {
		display: flex;
		align-items: center;
		gap: 10px;
		flex-wrap: wrap;
	}
</style>
