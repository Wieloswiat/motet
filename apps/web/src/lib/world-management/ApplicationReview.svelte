<script lang="ts">
	import type {
		at_motet_pilot_applications as api,
		at_motet_pilot_worlddefs as defs
	} from '@motet/lexicons';
	import { guardProse } from '#lib/member-play/leave.js';
	import { byteLength } from '#lib/text.js';
	import type { Action } from './Applications.svelte';
	import { invalidText } from './ApplicationField.svelte';
	import ApplicationAnswers from './ApplicationAnswers.svelte';

	let {
		result,
		send,
		archived
	}: { result: api.ApplicationsOutput; send: (input: Action) => void; archived: boolean } =
		$props();

	let selected = $state(0);
	const current = $derived(result.applications[selected]);

	const approvalsClosed = $derived(archived || result.closed || result.joinPolicy !== 'approval');

	const expired = $derived(
		!!result.details.config?.recruiting?.closesAt &&
			Date.parse(result.details.config.recruiting.closesAt) <= Date.now()
	);

	// Pending applications cannot edit after the deadline unless asked for changes.
	const intakeClosed = $derived(
		!approvalsClosed && current?.status === 'pending' && expired && result.remaining !== 0
	);

	let action = $state('');
	const actionBlocked = $derived(archived && action !== 'decline');
	let note = $state('');
	const badNote = $derived(invalidText(note.trim(), 1000, true));
	export const canLeave = guardProse(() => !!note.trim());

	function name(app: defs.Application) {
		return app.answers?.find((answer) => answer.id === 'name')?.value[0] ?? app.member;
	}

	function cancel() {
		action = '';
		note = '';
	}

	function decide() {
		if (!action || actionBlocked || badNote || (action === 'revise' && !note.trim())) return;
		send({
			action,
			member: current.member,
			version: current.version,
			revision: action === 'accept' ? result.revision : undefined,
			note: note.trim() || undefined
		});
	}
</script>

{#if current}
	<div class="layout">
		<div class="queue">
			{#each result.applications as app, i (app.member)}
				<button
					class="appitem"
					type="button"
					aria-current={selected === i}
					onclick={() => {
						if (selected !== i && canLeave()) {
							cancel();
							selected = i;
						}
					}}
				>
					<span class="m-avatar m-avatar--kind_character m-avatar--size_md" aria-hidden="true"
						>{[...name(app)][0]?.toUpperCase()}</span
					><strong dir="auto">{name(app)}</strong>
					<span class="m-field__help"
						>{app.status === 'pending' ? 'Awaiting review' : 'Changes requested'} · {new Date(
							app.updatedAt
						).toLocaleDateString()}</span
					>
				</button>
			{/each}
		</div>
		<div class="detail">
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
			{#if approvalsClosed}
				<p>Approvals are closed.</p>
			{/if}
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
			{#if !action}
				<div class="row">
					{#if !archived && current.status === 'pending'}
						{#if !approvalsClosed && current.revision === result.revision}
							<button
								type="button"
								class="m-button m-button--variant_filled"
								onclick={() => (action = 'accept')}
								><span class="m-icon" aria-hidden="true">check</span>Approve</button
							>
						{/if}
						<button
							type="button"
							class="m-button m-button--variant_tonal"
							onclick={() => (action = 'revise')}
							><span class="m-icon" aria-hidden="true">edit_note</span>Ask for changes</button
						>
					{/if}
					<button
						type="button"
						class="m-button m-button--variant_text m-button--tone_danger"
						onclick={() => (action = 'decline')}>Decline</button
					>
				</div>
			{:else}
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
								bind:value={note}
								rows="4"
								maxlength="1000"
								autocomplete="off"
								required={action === 'revise'}
								aria-invalid={badNote}></textarea>
							<span class="m-textarea__footer"
								><span class="m-textarea__counter" data-state={badNote ? 'over' : 'ok'}
									>{byteLength(note.trim())} / 1000 bytes</span
								></span
							>
						</span></label
					>
				{/if}
				<div class="row">
					<button
						type="button"
						class="m-button m-button--variant_filled"
						disabled={actionBlocked || badNote || (action === 'revise' && !note.trim())}
						onclick={decide}
						>{action === 'accept'
							? 'Confirm approval'
							: action === 'revise'
								? 'Send request'
								: 'Confirm decline'}</button
					>
					<button type="button" class="m-button m-button--variant_text" onclick={cancel}
						>Cancel</button
					>
				</div>
			{/if}
		</div>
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
		flex: 1 1 220px;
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
