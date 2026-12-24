<script lang="ts">
	import { flushSync, onMount } from 'svelte';
	import { at_motet_pilot_away as api } from '@motet/lexicons';
	import { procedure, XrpcError } from '#lib/api.js';
	import RenewSession from '#lib/components/RenewSession.svelte';
	import { clearOnLeave } from '#lib/moderation/api.js';
	import { localPreferences } from '#lib/motet/local-preferences.svelte.js';
	import { isString } from '#lib/text.js';
	import { nextTid } from '#lib/tid.js';
	import AwayEditor, { type Change } from './AwayEditor.svelte';

	let {
		actor,
		world,
		list = false,
		archived = false
	}: { actor: string; world: string; list?: boolean; archived?: boolean } = $props();

	const prefs = localPreferences();
	let result = $state.raw<api.AwayOutput>();
	let retry = $state.raw<api.AwayInput>();
	let editor = $state<{ canLeave: () => boolean }>();
	let inFlight = $state.raw<AbortController>();
	const busy = $derived(!!inFlight);
	let renew = $state(false);
	let conflict = $state(false);
	let hidden = $state(false);
	let issue = $state('');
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

	const signal = clearOnLeave(() => {
		hidden = true;
		result = undefined;
		retry = undefined;
	});

	onMount(() => {
		if (!list) refresh();
	});

	function hideList() {
		inFlight?.abort();
		inFlight = undefined;
		result = undefined;
	}

	function visibilityChanged() {
		// Membership can end in another tab. Keep personal drafts, never the shared list.
		if (list && document.hidden) flushSync(hideList);
		else checkTime();
	}

	function refresh() {
		if (busy || (editor && !editor.canLeave())) return;
		result = undefined;
		void send({ actor, world, action: list ? 'list' : 'status' });
	}

	function change(edit: Change) {
		if (busy || conflict || retry || !result || (archived && edit.action === 'set')) return;
		void send({ actor, world, ...edit, revision: result.revision, op: nextTid() });
	}

	function matches(reply: api.AwayOutput) {
		if (reply.world !== world || !isString(reply.revision) || !reply.revision) return false;

		if (reply.own && (reply.own.did !== actor || Number.isNaN(returnsAt(reply.own)))) return false;

		if (!list) return reply.entries === undefined;

		return Array.isArray(reply.entries) && reply.entries.length <= 256;
	}

	async function send(input: api.AwayInput) {
		if (signal.aborted || busy || (list && document.hidden)) return;
		// Background tabs can resume before their timers fire.
		checkTime();

		if (input.op && expired) return;
		const request = new AbortController();
		const current = () => !signal.aborted && inFlight === request;
		inFlight = request;
		issue = '';
		retry = undefined;
		renew = false;
		conflict = false;

		try {
			const reply = await procedure<api.AwayInput, api.AwayOutput>(
				api.AwayNsid,
				input,
				AbortSignal.any([signal, request.signal, AbortSignal.timeout(35_000)]),
				input.actor
			);

			if (!current()) return;

			if (!matches(reply)) {
				result = undefined;
				issue = 'Could not verify Away status.';

				return;
			}

			// An exact retry can return a later edit or an expired absence.
			checkedAt = Date.now();
			result = reply;
		} catch (error) {
			if (!current()) return;
			const code = error instanceof XrpcError ? error.error : '';

			if (error instanceof XrpcError && [401, 403, 404].includes(error.status)) {
				result = undefined;
				renew = code === 'OAuthSessionRequired';

				if (!renew) issue = 'Only current World members can check Away status.';
			} else if (code === 'Conflict') {
				conflict = true;
				issue = 'Your Away status changed. Refresh before editing again.';
			} else if (code === 'InvalidRequest') {
				issue = 'Check your return date and note.';
			} else if (input.op) {
				retry = input;
				issue = 'Couldn’t confirm the change. Retry or refresh to check.';
			} else issue = 'Couldn’t check Away status.';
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

{#if !hidden && (list || result || busy || issue || renew)}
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
					<button class="m-button m-button--variant_text" type="button" onclick={hideList}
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
					disabled={busy || !!retry || conflict || expired}
				/>
			{/key}
		{/if}
		{#if busy}<p role="status">Checking Away status…</p>{/if}
		{#if issue && !expired}<p role="alert">{issue}</p>{/if}
		{#if renew}
			<p>Update permissions to check Away status.</p>
			<RenewSession {actor} />
		{/if}
		{#if !list && (retry || conflict || expired || !result) && !busy}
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
