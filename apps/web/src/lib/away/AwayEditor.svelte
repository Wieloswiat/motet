<script module lang="ts">
	export type Change = { action: 'set'; note?: string; until?: string } | { action: 'clear' };
</script>

<script lang="ts">
	import { untrack } from 'svelte';
	import type { at_motet_pilot_away as api } from '@motet/lexicons';
	import { guardProse } from '#lib/member-play/leave.js';
	import { localDay, noteIssue, returnTime } from './draft.js';

	let {
		own,
		change,
		archived,
		expired,
		paused,
		pending,
		disabled
	}: {
		own?: api.Entry;
		change: (edit: Change) => void;
		archived: boolean;
		expired: boolean;
		paused: boolean;
		pending: boolean;
		disabled: boolean;
	} = $props();

	const id = $props.id();
	let active = $state(untrack(() => !!own));
	let day = $state(untrack(() => localDay(own?.until)));
	let note = $state(untrack(() => own?.note ?? ''));

	const dirty = $derived(
		active !== !!own || day !== localDay(own?.until) || note !== (own?.note ?? '')
	);

	const problem = $derived(noteIssue(note.trim()));
	let dateIssue = $state('');
	let dateInput = $state<HTMLInputElement>();

	export function editing(): boolean {
		return dirty || pending;
	}

	export const canLeave = guardProse(editing);

	function toggle() {
		if (disabled || (archived && !active) || !canLeave()) return;

		if (own) {
			change({ action: 'clear' });

			return;
		}

		active = !active;
		day = '';
		note = '';
		dateIssue = '';
	}

	function save() {
		if (!active || archived || disabled || !dirty || problem || !dateInput?.reportValidity())
			return;
		const until = returnTime(day, own?.until);

		if (until === null) {
			dateIssue = 'Choose a future return date within 365 days.';

			return;
		}

		change({ action: 'set', until, note: note.trim() || undefined });
	}
</script>

{#if !paused}
	<div class="editor">
		<div class="row">
			<div>
				<h2 id="{id}-title">Away</h2>
				<p class="m-field__help" id="{id}-help" role="status">
					{#if expired}
						Your return time has passed. Refresh your Away status.
					{:else if archived}
						This World is archived.
					{:else if own}
						You’re away. Your turns are skipped.
					{:else}
						Skip your turns while you’re away.
					{/if}
				</p>
			</div>
			<button
				class="m-switch__root"
				type="button"
				role="switch"
				aria-checked={active && !expired}
				aria-labelledby="{id}-title"
				aria-describedby="{id}-help"
				disabled={disabled || (archived && !active)}
				onclick={toggle}
			>
				<span class="m-switch__thumb"></span>
			</button>
		</div>
		{#if active && (!expired || dirty)}
			<fieldset disabled={disabled || archived}>
				<div class="m-field__root date">
					<label class="m-field__label" for="{id}-day">Return date</label>
					<div class="m-input__root">
						<input
							class="m-input__control"
							id="{id}-day"
							type="date"
							autocomplete="off"
							bind:this={dateInput}
							aria-describedby="{id}-time"
							bind:value={day}
							oninput={() => (dateIssue = '')}
						/>
					</div>
					<p class="m-field__help" id="{id}-time">
						{#if own?.until && day === localDay(own.until)}
							{new Date(own.until).toLocaleTimeString(undefined, {
								hour: 'numeric',
								minute: '2-digit',
								timeZoneName: 'short'
							})}
						{:else}Optional · midnight, local time{/if}
					</p>
					{#if dateIssue}<p role="alert" class="m-field__help" data-tone="danger">
							{dateIssue}
						</p>{/if}
				</div>
				<div class="m-textarea__root">
					<label class="m-field__label" for="{id}-note">Note to the table</label>
					<textarea
						class="m-textarea__control m-textarea__control--face_ui"
						id="{id}-note"
						dir="auto"
						bind:value={note}
						rows="2"
						placeholder="Optional"
						autocomplete="off"
						spellcheck="false"></textarea>
					{#if problem}<p role="alert" class="m-field__help" data-tone="danger">{problem}</p>{/if}
				</div>
				{#if !own}
					<p id="{id}-consent">
						Only current members of this World can see your Away status, return date and note.
					</p>
				{/if}
				<button
					class="m-button m-button--variant_filled"
					type="button"
					aria-describedby={own ? undefined : `${id}-consent`}
					onclick={save}
					disabled={!dirty || !!problem || !!dateIssue}
				>
					{own ? 'Save changes' : 'Share Away status'}
				</button>
			</fieldset>
		{/if}
	</div>
{/if}

<style>
	.editor,
	fieldset {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		width: 100%;
		min-width: 0;
		gap: 16px;
	}
	.row {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 16px;
	}
	fieldset {
		background: var(--surface-quiet);
		border-radius: var(--radius-lg);
		padding: 16px;
	}
	.date {
		max-width: 220px;
	}
	textarea {
		--rows: 2;
	}
	fieldset button {
		justify-self: start;
	}
</style>
