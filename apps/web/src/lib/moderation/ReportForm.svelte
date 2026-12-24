<script lang="ts">
	import { resolve } from '$app/paths';
	import { onMount, tick } from 'svelte';
	import { XrpcError } from '#lib/api.js';
	import { guardProse } from '#lib/member-play/leave.js';
	import { validWorldHandle } from '#lib/motet/world-name.js';
	import {
		clearOnLeave,
		measureNote,
		reasons,
		reports,
		type ReportTarget,
		type Submission
	} from './api.js';
	import SafetyPanel from './SafetyPanel.svelte';

	let {
		actor,
		subject,
		post,
		handle,
		checking = false,
		showExcerpt = true,
		close
	}: ReportTarget & {
		checking?: boolean;
		showExcerpt?: boolean;
		close: () => void;
	} = $props();

	const id = $props.id();
	let dialog: HTMLDialogElement;
	let title: HTMLHeadingElement;
	let reason = $state('');
	let consent = $state(false);
	let note = $state('');
	let sent = $state(false);
	let busy = $state(false);
	let issue = $state('');
	let retry = $state.raw<Submission>();
	const measure = $derived(measureNote(note));
	const invalid = $derived(checking || !!measure.error || !reason || !consent);
	const signal = clearOnLeave(() => close());
	const canDiscard = guardProse(() => !sent && !!note);

	onMount(() => {
		dialog.showModal();
		title.focus();
	});

	function cancel() {
		if (!busy && canDiscard()) dialog.close();
	}

	async function send() {
		if (busy || invalid || sent || signal.aborted) return;
		busy = true;
		issue = '';

		const request: Submission = retry ?? {
			actor,
			subject,
			recipient: 'motet',
			action: 'report',
			op: crypto.randomUUID(),
			uri: post?.uri,
			cid: post?.cid,
			reason,
			note: note.trim() || undefined
		};

		try {
			const { reports: items } = await reports(request, signal);

			if (signal.aborted) return;
			const [item] = items;

			if (
				items.length !== 1 ||
				!item?.id ||
				item.uri !== request.uri ||
				item.cid !== request.cid ||
				item.subject !== subject ||
				item.reason !== reason
			)
				throw new Error('Unconfirmed report');
			sent = true;
			note = '';
			retry = undefined;
			await tick();

			if (!signal.aborted) title.focus();
		} catch (error) {
			if (signal.aborted) return;
			const code = error instanceof XrpcError ? error.error : '';

			if (code === 'Unavailable')
				issue = 'No eligible Motet operator is available for this report.';
			else if (code === 'InvalidRequest' || code === 'NotFound')
				issue = 'Check the account and note. Only admitted public posts can be reported.';
			else if (error instanceof XrpcError && [401, 403].includes(error.status))
				issue = 'Check that you’re still signed in as the same player.';
			else {
				retry = request;
				issue =
					'Could not confirm delivery. Check Your reports in Settings or retry this exact report.';
			}
		} finally {
			busy = false;
		}
	}
</script>

<dialog
	bind:this={dialog}
	class="m-dialog__root"
	aria-labelledby="{id}-title"
	oncancel={(event) => {
		event.preventDefault();
		cancel();
	}}
	onclose={close}
>
	<div class="body">
		<h2 class:sent tabindex="-1" bind:this={title} class="m-dialog__title" id="{id}-title">
			<span class="m-icon" aria-hidden="true">{sent ? 'check_circle' : 'report'}</span>
			{sent ? 'Report sent' : post ? 'Report this post' : 'Report this account'}
		</h2>
		<div class="target">
			<span class="m-avatar m-avatar--size_md m-avatar--kind_account" aria-hidden="true"
				><span class="m-icon">{post ? 'forum' : 'person'}</span></span
			>
			<div>
				{#if validWorldHandle(handle)}<strong>@{handle}</strong>{/if}
				<div>{subject}</div>
				{#if post}
					{#if showExcerpt && post.excerpt}<p class="excerpt" dir="auto">{post.excerpt}</p>{/if}
					<details><summary>Reported version</summary>{post.uri}<br />{post.cid}</details>
				{/if}
			</div>
		</div>
		{#if sent}
			<p role="status">
				Motet moderation received your report. Check <a href={resolve('/settings#moderation')}
					>Your reports</a
				> for updates.
			</p>
			<SafetyPanel {actor} {subject} deferRefresh />
			<div class="m-dialog__actions">
				<button class="m-button m-button--variant_filled" type="button" onclick={cancel}
					>Done</button
				>
			</div>
		{:else}
			<fieldset disabled={busy || !!retry} class="m-fieldset__root">
				<legend class="m-fieldset__legend">What’s wrong?</legend>
				<div class="m-radio__root">
					{#each reasons as [value, label] (value)}
						{#if post || value !== 'rules'}
							<label class="m-radio__item"
								><input
									class="m-radio__control"
									type="radio"
									name="{id}-reason"
									{value}
									bind:group={reason}
								/><span class="m-radio__text"><span class="m-radio__label">{label}</span></span
								></label
							>
						{/if}
					{/each}
				</div>
			</fieldset>
			{#if reason === 'danger'}
				<div
					class="m-alert__root m-alert__root--tone_caution m-alert__root--variant_inline"
					role="alert"
				>
					<span class="m-icon" aria-hidden="true">warning</span>
					<p>
						If someone is in danger right now, contact local emergency services. Reports aren’t read
						in real time.
					</p>
				</div>
			{/if}
			<div class="m-textarea__root">
				<label class="m-field__label" for="{id}-note">Anything to add?</label>
				<textarea
					id="{id}-note"
					class="m-textarea__control m-textarea__control--face_ui"
					rows="2"
					placeholder="Optional"
					spellcheck="false"
					autocomplete="off"
					disabled={busy || !!retry}
					aria-invalid={!!measure.error}
					aria-describedby="{id}-count"
					bind:value={note}></textarea>
				<div class="m-textarea__footer">
					<span></span><span
						class="m-textarea__counter"
						id="{id}-count"
						data-state={measure.error ? 'over' : (measure.count ?? 0) > 1800 ? 'near' : undefined}
						>{measure.error ?? `${measure.count} / 2000`}</span
					>
				</div>
			</div>
			<label class="m-checkbox__root">
				<input
					class="m-checkbox__control"
					type="checkbox"
					bind:checked={consent}
					disabled={busy || !!retry}
					aria-labelledby="{id}-recipient"
					aria-describedby="{id}-disclosure"
				/>
				<span class="m-checkbox__text">
					<span class="m-checkbox__label" id="{id}-recipient">Send only to Motet moderation</span>
					<span class="m-checkbox__description" id="{id}-disclosure"
						>Motet’s operator sees your account ({actor}), the reported {post
							? 'post address, version and author'
							: 'account'}, reason and note. The operator also handles reports against World owners.
						No copy goes to the World, its owner, GMs or host. You can’t recall a sent report.</span
					>
				</span>
			</label>
			{#if checking}<p role="status">Checking safety settings…</p>{/if}
			{#if issue}<p role="alert">{issue}</p>{/if}
			<div class="m-dialog__actions">
				<button
					class="m-button m-button--variant_text m-button--tone_neutral"
					type="button"
					disabled={busy}
					onclick={cancel}>Cancel</button
				>
				<button
					class="m-button m-button--variant_filled m-button--tone_danger"
					type="button"
					disabled={busy || invalid}
					onclick={send}>{busy ? 'Sending…' : retry ? 'Retry report' : 'Send report'}</button
				>
			</div>
		{/if}
	</div>
</dialog>

<style>
	dialog {
		margin: auto;
		box-sizing: border-box;
		width: min(560px, calc(100vw - 24px));
		max-height: calc(100dvh - 24px);
		overflow: auto;
		overscroll-behavior: contain;
		color: var(--ink);
		font: 400 15px/1.45 var(--font-ui);
		overflow-wrap: anywhere;
	}
	.body {
		display: flex;
		flex-direction: column;
		gap: 16px;
	}
	h2,
	.m-dialog__actions {
		display: flex;
		gap: 8px;
		align-items: center;
		margin: 0;
		flex-wrap: wrap;
	}
	h2.sent .m-icon {
		color: var(--positive-ink);
	}
	h2 .m-icon,
	p[role='alert'] {
		color: var(--danger-ink);
	}
	p,
	fieldset {
		margin: 0;
		min-width: 0;
	}
	.target {
		display: grid;
		grid-template-columns: auto minmax(0, 1fr);
		align-items: center;
		gap: 12px;
		padding: 12px 14px;
		background: var(--surface-quiet);
		border-radius: var(--radius-md);
		font-size: 13px;
		color: var(--ink-muted);
	}
	.target strong {
		color: var(--ink);
		font-size: 15px;
	}
	.m-textarea__counter {
		white-space: normal;
	}
	summary {
		cursor: pointer;
	}
	.excerpt {
		display: -webkit-box;
		overflow: hidden;
		-webkit-line-clamp: 2;
		line-clamp: 2;
		-webkit-box-orient: vertical;
	}
	@media (max-width: 480px) {
		dialog {
			padding: 16px;
		}
	}
</style>
