<script lang="ts">
	import { flushSync, onMount, untrack } from 'svelte';
	import { at_motet_pilot_away as api, at_motet_pilot_memberaway as member } from '@motet/lexicons';
	import { procedure, XrpcError } from '#lib/api.js';
	import RenewSession from '#lib/components/RenewSession.svelte';
	import { localPreferences } from '#lib/motet/local-preferences.svelte.js';
	import { isString } from '#lib/text.js';
	import { nextTid } from '#lib/tid.js';
	import AwayEditor, { type Change } from './AwayEditor.svelte';

	let {
		actor,
		world,
		list = false,
		archived = false,
		membersOnly = false,
		onDenied
	}: {
		actor: string;
		world: string;
		list?: boolean;
		archived?: boolean;
		membersOnly?: boolean;
		onDenied?: () => void;
	} = $props();

	const prefs = localPreferences();
	let result = $state.raw<api.AwayOutput>();
	let retry = $state.raw<api.AwayInput>();
	let editor = $state<{ canLeave: () => boolean; editing: () => boolean }>();
	let inFlight = $state.raw<AbortController>();
	const busy = $derived(!!inFlight);
	let renew = $state(false);
	let conflict = $state(false);
	let hidden = $state(false);
	let paused = $state(false);
	let stale = $state(false);
	let issue = $state('');
	const unconfirmed = 'Couldn’t confirm the change. Retry or refresh to check.';
	let checkedAt = $state(0);
	const entries = $derived(result?.entries?.filter((entry) => returnsAt(entry) > checkedAt));
	const expired = $derived(!list && returnsAt(result?.own) <= checkedAt);

	function returnsAt(entry?: api.Entry) {
		return entry?.until === undefined ? Infinity : Date.parse(entry.until);
	}

	function checkTime() {
		// A clock correction must not make an expired note visible again.
		checkedAt = Math.max(checkedAt, Date.now());
	}

	$effect(() => {
		let next = list ? Infinity : returnsAt(result?.own);

		for (const entry of entries ?? []) next = Math.min(next, returnsAt(entry));

		if (!Number.isFinite(next) || next <= checkedAt) return;
		let timer: number;

		// Return dates can exceed the browser's signed 32-bit timeout range.
		function wait() {
			const remaining = next - Date.now();

			if (remaining > 0) timer = window.setTimeout(wait, Math.min(remaining, 86_400_000));
			else checkTime();
		}

		wait();

		return () => window.clearTimeout(timer);
	});

	const session = new AbortController();
	const { signal } = session;

	onMount(() => {
		function leave() {
			session.abort();
			flushSync(() => {
				hidden = true;
				result = undefined;
				retry = undefined;
			});
		}

		function loseAccount() {
			if (!membersOnly) return leave();
			// Only the portal can resume an unfinished edit after checking this account again.
			flushSync(() => {
				stale = true;
				issue = '';
				renew = false;
				conceal();
			});
		}

		window.addEventListener('motet:stale-account', loseAccount, { signal });
		window.addEventListener('motet:leaving-account', leave, { signal });
		window.addEventListener('pagehide', leave, { signal });

		return () => session.abort();
	});

	export function isBusy() {
		return busy;
	}

	export function canLeave(): boolean {
		return editor?.canLeave() ?? true;
	}

	// No in-flight response or retry can follow a change of account, World or audience.
	const visit = $derived({ actor, world, list, membersOnly });

	$effect.pre(() => {
		const target = visit;
		untrack(() => {
			inFlight?.abort();
			inFlight = undefined;
			result = undefined;
			retry = undefined;
			issue = '';
			renew = false;
			conflict = false;
			paused = target.membersOnly && !target.list && document.hidden;

			if (!target.list && !paused) void send({ actor, world, action: 'status' });
		});
	});

	export function conceal() {
		inFlight?.abort();
		inFlight = undefined;
		paused = membersOnly && !list;

		if (!paused || (!retry && !editor?.editing())) result = undefined;
	}

	export function resume() {
		stale = false;

		if (paused) void send({ actor, world, action: 'status' });
	}

	function visibilityChanged() {
		// Keep an editor in memory until the World confirms access again. Never reopen the list.
		if ((list || membersOnly) && document.hidden) flushSync(conceal);
		else if (paused && !stale) resume();
		else checkTime();
	}

	function refresh() {
		if (busy || !canLeave()) return;
		result = undefined;
		retry = undefined;
		void send({ actor, world, action: list ? 'list' : 'status' });
	}

	function change(edit: Change) {
		if (paused || busy || conflict || retry || !result || (archived && edit.action === 'set'))
			return;
		void send({ actor, world, ...edit, revision: result.revision, op: nextTid() });
	}

	function matches(reply: api.AwayOutput) {
		if (reply.world !== world || !isString(reply.revision) || !reply.revision) return false;

		if (reply.own && (reply.own.did !== actor || Number.isNaN(returnsAt(reply.own)))) return false;

		if (!list) return reply.entries === undefined;

		return Array.isArray(reply.entries) && reply.entries.length <= 256;
	}

	function changedElsewhere() {
		conflict = true;
		issue = 'Your Away status changed. Refresh before editing again.';
	}

	async function send(input: api.AwayInput) {
		if (signal.aborted || stale || busy || ((list || membersOnly) && document.hidden)) return;

		if (input.actor !== actor || input.world !== world || (paused && input.op)) return;
		// Background tabs can resume before their timers fire.
		checkTime();

		if (input.op && expired) return;
		const request = new AbortController();
		const target = visit;
		const current = () => !signal.aborted && inFlight === request && target === visit;
		inFlight = request;
		issue = '';
		renew = false;

		// Hiding a tab may interrupt a write after it commits.
		if (input.op) retry = input;

		try {
			const reply = await procedure<api.AwayInput, api.AwayOutput>(
				membersOnly ? member.MemberAwayNsid : api.AwayNsid,
				input,
				AbortSignal.any([signal, request.signal, AbortSignal.timeout(35_000)]),
				input.actor
			);

			if (!current()) return;

			if (!matches(reply)) {
				result = undefined;
				retry = undefined;
				issue = 'Could not verify Away status.';

				return;
			}

			const resumingDraft = paused && result;
			paused = false;
			checkTime();

			// A fresh read can unlock an editor but never rebase its draft.
			if (resumingDraft) {
				if (retry) issue = unconfirmed;
				else if (conflict || reply.revision !== resumingDraft.revision) changedElsewhere();

				return;
			}

			// An exact retry can return a later edit or an expired absence.
			retry = undefined;
			conflict = false;
			result = reply;
		} catch (error) {
			if (!current()) return;
			const code = error instanceof XrpcError ? error.error : '';

			if (error instanceof XrpcError && (error.status === 401 || code === 'AuthRequired')) {
				window.dispatchEvent(new Event('motet:stale-account'));

				return;
			}

			if (error instanceof XrpcError && [403, 404].includes(error.status)) {
				result = undefined;
				retry = undefined;
				renew = code === 'OAuthSessionRequired';

				if (!renew) {
					issue = 'Only current World members can check Away status.';

					if (membersOnly) onDenied?.();
				}
			} else if (!input.op) issue = 'Couldn’t check Away status.';
			else if (code === 'Conflict') {
				retry = undefined;
				changedElsewhere();
			} else if (code === 'InvalidRequest') {
				retry = undefined;
				issue = 'Check your return date and note.';
			} else issue = unconfirmed;
		} finally {
			if (current()) inFlight = undefined;
		}
	}
</script>

<svelte:document onvisibilitychange={visibilityChanged} />
<svelte:window
	onpageshow={(event) => {
		if (event.persisted) location.reload();
	}}
/>

{#if !hidden && ((!stale && list) || result || busy || issue || renew)}
	<section aria-label={list ? 'Away players' : 'Your Away status'} aria-busy={busy}>
		{#if list}
			<div class="actions">
				<button
					class="m-button m-button--variant_outline"
					type="button"
					disabled={busy}
					onclick={refresh}
				>
					<span class="m-icon" aria-hidden="true">bedtime</span>
					{result ? 'Refresh away players' : 'Show away players'}
				</button>
				{#if result}
					<button class="m-button m-button--variant_text" type="button" onclick={conceal}
						>Hide list</button
					>
				{/if}
			</div>
			{#if entries}
				<ul>
					{#each entries as entry (entry.did)}
						<li>
							<strong><bdi>{entry.did === actor ? 'You' : entry.did}</bdi></strong>
							<span class="m-meta"
								><span class="m-icon m-icon--sm" aria-hidden="true">bedtime</span>
								{#if entry.until}Away until <time datetime={entry.until}
										>{prefs.dateLabel(entry.until)}</time
									>{:else}Away{/if}
							</span>
							{#if entry.note}<p dir="auto">{entry.note}</p>{/if}
						</li>
					{:else}
						<li>Nobody is away.</li>
					{/each}
				</ul>
			{/if}
		{:else if result}
			{#key result}
				<AwayEditor
					bind:this={editor}
					own={result.own}
					{archived}
					{change}
					{expired}
					{paused}
					pending={membersOnly && !!retry}
					disabled={busy || !!retry || conflict || expired}
				/>
			{/key}
		{/if}
		{#if busy}<p role="status">Checking Away status…</p>{/if}
		{#if issue && (paused || !expired)}<p role="alert">{issue}</p>{/if}
		{#if renew}
			<p>Update permissions to check Away status.</p>
			<RenewSession {actor} />
		{/if}
		{#if paused && !busy && result && !stale}
			<button
				class="m-button m-button--variant_text"
				type="button"
				onclick={() => send({ actor, world, action: 'status' })}>Check Away access</button
			>
		{:else if !stale && !list && (retry || conflict || expired || !result) && !busy}
			<div class="actions">
				{#if retry && !expired}
					{@const pending = retry}
					<button
						class="m-button m-button--variant_outline"
						type="button"
						onclick={() => send(pending)}>Retry change</button
					>
				{/if}
				<button class="m-button m-button--variant_text" type="button" onclick={refresh}
					>Refresh Away status</button
				>
			</div>
		{/if}
	</section>
{/if}

<style>
	section {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		justify-items: start;
		gap: 12px;
		overflow-wrap: anywhere;
	}
	.actions,
	li {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 8px;
	}
	ul {
		width: 100%;
		border-top: 1px solid var(--line);
	}
	li {
		padding-block: 14px;
		border-bottom: 1px solid var(--line);
	}
	strong {
		flex: 1 1 17rem;
	}
	.m-meta {
		flex-wrap: wrap;
		white-space: normal;
	}
	li p {
		width: 100%;
		white-space: pre-wrap;
	}
	[role='alert'] {
		color: var(--danger-ink);
	}
</style>
