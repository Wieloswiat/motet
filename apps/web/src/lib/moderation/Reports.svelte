<script lang="ts">
	import { resolve } from '$app/paths';
	import { onMount, tick } from 'svelte';
	import { XrpcError } from '#lib/api.js';
	import LocalChoice from '#lib/components/LocalChoice.svelte';
	import { localPreferences } from '#lib/motet/local-preferences.svelte.js';
	import { clearOnLeave, reasons, reports, type Report } from './api.js';
	import ReportedPost from './ReportedPost.svelte';

	let {
		actor,
		review = false,
		onAccess
	}: {
		actor: string;
		review?: boolean;
		onAccess?: (moderator: boolean, available?: boolean) => void;
	} = $props();

	const id = $props.id();
	const prefs = localPreferences();
	let status = $state('open');
	let rows = $state.raw<Report[]>();
	let cursor = $state<string>();
	let selected = $state.raw<Report>();
	let heading = $state<HTMLHeadingElement>();
	let busy = $state(false);
	let message = $state('');
	let issue = $state('');

	const signal = clearOnLeave(() => {
		rows = undefined;
		selected = undefined;
		cursor = undefined;
		message = '';
		issue = 'Reload to check your account.';
	});

	onMount(() => {
		void load();
	});

	function label(entry: Report) {
		return reasons.find(([key]) => key === entry.reason)?.[1] ?? entry.reason;
	}

	async function load(next?: string) {
		if (busy || signal.aborted) return;
		busy = true;
		rows = undefined;
		selected = undefined;
		cursor = undefined;
		issue = '';
		message = '';

		try {
			const result = await reports(
				{
					actor,
					action: review ? 'list' : 'history',
					status: review ? status : undefined,
					cursor: next
				},
				signal
			);

			if (signal.aborted) return;

			if (
				(review && !result.moderator) ||
				result.reports.some(
					(row) =>
						row.subject === actor || row.reporter || row.note || (review && row.status !== status)
				)
			)
				throw new Error('Unconfirmed reports');
			rows = result.reports;
			cursor = result.cursor;
			onAccess?.(result.moderator, result.available);
		} catch {
			if (!signal.aborted) {
				onAccess?.(false);
				issue = 'Couldn’t load reports. Check your account and refresh.';
			}
		} finally {
			busy = false;
		}
	}

	async function open(row: Report, action: 'read' | 'resolve' | 'dismiss') {
		if (busy || signal.aborted || !review || document.hidden) return;
		const decision = action !== 'read';

		if (
			decision &&
			(selected?.id !== row.id ||
				row.status !== 'open' ||
				!window.confirm(
					`${action === 'resolve' ? 'Resolve' : 'Dismiss'} this report? The reporter will see this status. You can’t undo it.`
				))
		)
			return;
		busy = true;
		issue = '';
		message = '';
		selected = undefined;

		try {
			const result = await reports({ actor, action, id: row.id }, signal);

			if (signal.aborted || document.hidden) return;
			const [item] = result.reports;

			if (
				!result.moderator ||
				result.reports.length !== 1 ||
				item?.id !== row.id ||
				item.subject !== row.subject ||
				item.uri !== row.uri ||
				item.cid !== row.cid ||
				item.reason !== row.reason ||
				item.reporter === actor ||
				item.subject === actor
			)
				throw new Error('Different case');

			if (decision) {
				if (item.status !== (action === 'resolve' ? 'resolved' : 'dismissed'))
					throw new Error('Unconfirmed decision');
				rows = rows?.filter((other) => other.id !== item.id);
				message = `Report ${item.status}.`;
			} else {
				if (!item.reporter) throw new Error('Missing reporter');
				selected = item;
				await tick();

				if (!signal.aborted) heading?.focus();
			}
		} catch (error) {
			if (signal.aborted) return;
			rows = undefined;
			cursor = undefined;
			issue =
				error instanceof XrpcError && error.error === 'Conflict'
					? 'Someone already reviewed this report. Refresh to check the decision.'
					: decision
						? 'Couldn’t confirm the decision. Refresh before trying again.'
						: 'Couldn’t open the report. Check your access and refresh.';
		} finally {
			busy = false;
		}
	}
</script>

<section aria-labelledby={id}>
	<header>
		<h3 {id}>{review ? 'Operator review' : 'Your reports'}</h3>
		<button
			class="m-button m-button--variant_text m-button--size_sm"
			disabled={busy || signal.aborted}
			type="button"
			onclick={() => load()}
			><span class="m-icon" aria-hidden="true">refresh</span>Refresh reports</button
		>
	</header>
	{#if review}
		<fieldset disabled={busy}>
			<LocalChoice
				label="Show reports"
				value={status}
				options={[
					['open', 'Open'],
					['resolved', 'Resolved'],
					['dismissed', 'Dismissed']
				]}
				choose={(value) => {
					status = value;
					void load();
				}}
			/>
		</fieldset>
	{/if}
	{#if issue}<p role="alert">{issue}</p>{/if}
	{#if busy || message}<p role="status">{busy ? 'Checking reports…' : message}</p>{/if}
	{#if rows}
		<div class="board">
			<div class="list">
				{#each rows as row (row.id)}
					{#if review}
						<button
							class="case"
							type="button"
							aria-current={row.id === selected?.id}
							disabled={busy}
							onclick={() => open(row, 'read')}
						>
							<span class="m-icon" aria-hidden="true">{row.uri ? 'forum' : 'person'}</span>
							<span
								><strong>{label(row)}</strong><small>{row.subject}</small><small
									>{prefs.dateLabel(row.createdAt)}</small
								></span
							>
						</button>
					{:else}
						<div class="entry">
							<div>
								<strong>{label(row)}</strong>
								<small>{row.subject}</small>
								{#if row.uri}<details>
										<summary>Reported version</summary>{row.uri}<br />{row.cid}
									</details>{/if}
								<div class="meta">
									<span class="m-meta"
										><span class="m-icon m-icon--sm" aria-hidden="true">shield</span>Motet
										moderation</span
									>
									<time datetime={row.createdAt}>{prefs.dateLabel(row.createdAt)}</time>
								</div>
							</div>
							<span class="m-chip m-chip--kind_fact"
								><span class="m-icon" aria-hidden="true"
									>{row.status === 'open' ? 'schedule' : 'check_circle'}</span
								>{row.status}</span
							>
						</div>
					{/if}
				{:else}
					<p>{review ? 'No reports in this view.' : 'You haven’t sent any reports.'}</p>
				{/each}
				{#if cursor}<button
						class="m-button m-button--variant_outline m-button--size_sm"
						disabled={busy}
						type="button"
						onclick={() => load(cursor)}>Older reports</button
					>{/if}
			</div>
			{#if selected}
				{@const item = selected}
				<article aria-labelledby="{id}-report">
					<h4 id="{id}-report" tabindex="-1" bind:this={heading}>{label(item)}</h4>
					<div class="quiet">
						<strong>Reported account</strong>
						<a
							data-sveltekit-preload-data="false"
							href={resolve('/profile/[author]', { author: encodeURIComponent(item.subject) })}
							>{item.subject}</a
						>
						{#if item.uri && item.cid}
							<small>{item.uri}<br />{item.cid}</small>
							<ReportedPost uri={item.uri} cid={item.cid} />
						{/if}
					</div>
					<div><strong>Reporter</strong><small>{item.reporter}</small></div>
					{#if item.note}<p class="quiet note" dir="auto">{item.note}</p>{:else}<p>No note.</p>{/if}
					<p>
						Reported {prefs.dateLabel(item.createdAt)} · {item.status}{item.closedAt
							? ` ${prefs.dateLabel(item.closedAt)}`
							: ''}
					</p>
					{#if item.status === 'open'}
						<p>Closing this report does not remove a post or restrict an account.</p>
						<div class="actions">
							<button
								class="m-button m-button--variant_tonal m-button--size_sm"
								type="button"
								onclick={() => open(item, 'resolve')}>Resolve</button
							>
							<button
								class="m-button m-button--variant_outline m-button--size_sm"
								type="button"
								onclick={() => open(item, 'dismiss')}>Dismiss</button
							>
						</div>
					{/if}
					<button
						class="m-button m-button--variant_text m-button--size_sm"
						type="button"
						onclick={() => (selected = undefined)}>Close details</button
					>
				</article>
			{/if}
		</div>
	{/if}
</section>

<style>
	section {
		overflow-wrap: anywhere;
	}
	header,
	.entry,
	.actions,
	.meta,
	.board {
		display: flex;
		align-items: center;
		gap: 8px 12px;
		flex-wrap: wrap;
	}
	header,
	.entry {
		justify-content: space-between;
	}
	.entry {
		border-bottom: 1px solid var(--line);
		padding-block: 14px;
		align-items: flex-start;
	}
	.entry > div {
		flex: 1 1 270px;
	}
	.entry .m-chip {
		text-transform: capitalize;
	}
	h3,
	h4 {
		font: 600 16px/22px var(--font-ui);
		margin: 0;
		scroll-margin-top: calc(var(--chrome-offset, 72px) + 32px);
	}
	small,
	.meta,
	p,
	details {
		display: block;
		color: var(--ink-muted);
		font: 400 13px/19px var(--font-ui);
		margin: 4px 0;
	}
	.meta {
		display: flex;
	}
	p {
		font-size: 14px;
	}
	summary {
		cursor: pointer;
	}
	fieldset {
		margin: 8px 0 16px;
		border: 0;
		min-width: 0;
		padding: 0;
	}
	.board {
		gap: 20px;
		align-items: flex-start;
	}
	.list {
		flex: 1 1 220px;
		min-width: 0;
		max-height: 60dvh;
		overflow: auto;
	}
	.case {
		display: grid;
		grid-template-columns: 24px minmax(0, 1fr);
		gap: 10px;
		padding: 10px;
		text-align: start;
		border-radius: var(--radius-md);
		width: 100%;
		overflow-wrap: anywhere;
	}
	.case:hover {
		background: var(--surface-quiet);
	}
	.case[aria-current='true'] {
		background: var(--accent-soft);
		color: var(--on-accent-soft);
	}
	.case[aria-current='true'] small {
		color: inherit;
	}
	article {
		flex: 999 1 345px;
		min-width: 0;
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 12px;
	}
	.quiet {
		display: grid;
		gap: 6px;
		grid-template-columns: minmax(0, 1fr);
		padding: 14px;
		background: var(--surface-quiet);
		border-radius: var(--radius-md);
	}
	.note {
		white-space: pre-wrap;
		color: var(--ink);
	}
	[role='alert'] {
		color: var(--danger-ink);
	}
</style>
