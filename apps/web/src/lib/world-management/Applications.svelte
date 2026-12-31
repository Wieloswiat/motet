<script module lang="ts">
	import { at_motet_pilot_applications as api } from '@motet/lexicons';

	export type Action = Pick<
		api.ApplicationsInput,
		| 'action'
		| 'version'
		| 'revision'
		| 'member'
		| 'answers'
		| 'note'
		| 'cursor'
		| 'reviewRevision'
		| 'keepDraft'
	>;

	export type Decision = {
		action: 'accept' | 'decline' | 'revise';
		member: string;
		version: string;
		note: string;
	};
</script>

<script lang="ts">
	import { resolve } from '$app/paths';
	import { flushSync, untrack } from 'svelte';
	import { procedure, XrpcError } from '#lib/api.js';
	import { guardProse } from '#lib/member-play/leave.js';
	import RenewSession from '#lib/components/RenewSession.svelte';
	import Application from './Application.svelte';
	import ApplicationReview from './ApplicationReview.svelte';

	let {
		world,
		actor,
		player,
		archived = false
	}: { world: string; actor: string; player?: string; archived?: boolean } = $props();

	// A live read supersedes an old archive notice, not one that arrives during the request.
	const pageStatus = $derived({ archived });
	let checkedPage = $state.raw<typeof pageStatus>();
	let result = $state.raw<api.ApplicationsOutput>();
	let retry = $state.raw<api.ApplicationsInput>();
	let busy = $state(false);
	let issue = $state('');
	let decision = $state('');
	let conflict = $state(false);
	let renew = $state(false);
	let stale = $state(false);
	let suspended = $state(false);
	let editor = $state(0);
	let applicant = $state<Application>();
	let reviewing = $state(false);
	const ownerView = $derived(player === undefined);
	const queue = $derived(ownerView || reviewing);
	const sessionActor = $derived(actor);
	const targetWorld = $derived(world);
	let pending: AbortController;
	let staged = $state<Decision>();
	let cursor: string | undefined;
	export const canLeave = guardProse(() => !!staged?.note.trim() || !!retry?.member);

	function conceal() {
		if (stale) return;
		flushSync(() => {
			pending.abort();
			pending = new AbortController();
			busy = false;
			issue = '';

			// The applicant may have unsent answers or a character draft. Keep the
			// editor mounted without its fields until a fresh status permits recovery.
			if (!queue) {
				suspended = !!result;

				return;
			}

			result = undefined;
			decision = '';

			if (!staged?.note.trim()) staged = undefined;

			if (retry) issue = 'This decision may already be saved. Retry it or refresh to check.';
		});
	}

	function clear() {
		pending.abort();
		reviewing = false;
		staged = undefined;
		cursor = undefined;
		result = undefined;
		retry = undefined;
		busy = false;
		decision = '';
		suspended = false;
	}

	function lock(event: Event) {
		if (event.type === 'motet:stale-account' && result && !queue) return conceal();
		flushSync(() => {
			stale = true;
			issue = 'Reload to check the signed-in account.';
		});
	}

	$effect(() => {
		if (stale) return;
		const action = ownerView ? 'list' : 'status';
		pending = new AbortController();
		const events = new AbortController();
		window.addEventListener('motet:stale-account', lock, { signal: events.signal });
		window.addEventListener('motet:leaving-account', lock, { signal: events.signal });
		window.addEventListener('motet:changing-account', conceal, { signal: events.signal });
		window.addEventListener('motet:account-check-failed', conceal, { signal: events.signal });
		const input = { actor: sessionActor, world: targetWorld, action };

		void request(input, pending.signal);

		return () => {
			events.abort();
			clear();
		};
	});

	function send(input: Action) {
		if (busy || suspended || pending.signal.aborted) return;

		const op =
			input.action === 'list' || input.action === 'status' ? undefined : crypto.randomUUID();

		staged = undefined;
		void request({ ...input, actor, world, op }, pending.signal);
	}

	function matchesView(reply: api.ApplicationsOutput, list: boolean) {
		if (
			reply.draft &&
			(queue ||
				!reply.member ||
				reply.applications.length !== 1 ||
				reply.applications[0].status !== 'accepted')
		)
			return false;

		// Neither owners nor appointed reviewers get decision history in a list.
		if (
			(list || (reviewing && reply.reviewer)) &&
			reply.applications.some((app) => app.status !== 'pending' && app.status !== 'revise')
		)
			return false;

		if (player === undefined) return !reply.reviewer;

		if (!reviewing) return reply.applications.every((app) => app.member === actor);

		return reply.member && reply.reviewer === true && reply.reviewers === undefined;
	}

	// Never move answers to a replacement question, or approval to a new audience.
	function resume(reply: api.ApplicationsOutput) {
		suspended = false;
		const sameVersion = result?.applications[0]?.version === reply.applications[0]?.version;

		if (applicant?.hasAnswers() || retry?.action === 'submit') {
			if (
				conflict ||
				!sameVersion ||
				result?.revision !== reply.revision ||
				result?.reviewRevision !== reply.reviewRevision ||
				reply.member ||
				reply.invited ||
				reply.closed
			) {
				conflict = true;
				issue = 'The application changed. Copy your answers before refreshing.';

				return;
			}
		} else if (!sameVersion || !result?.draft || !reply.draft) {
			conflict = false;
			editor++;
		}

		result = reply;

		if (retry) issue = 'This change may already be saved. Retry it or refresh to check.';
	}

	async function request(input: api.ApplicationsInput, signal: AbortSignal, recheck = false) {
		if (document.hidden || signal.aborted) return;
		// An archive update must not restart the initial read over an unsent draft.
		const pageAtStart = untrack(() => pageStatus);

		if (input.action === 'list') {
			reviewing = true;
			cursor = input.cursor;
		}

		// A withdrawn application may no longer be shared, even when a decision times out.
		if (!recheck && (!input.op || input.member)) result = undefined;

		// A stale-account signal can abort the wait after the World commits the change.
		if (input.op) retry = input;
		busy = true;
		issue = '';
		decision = '';

		if (!recheck && !input.op) conflict = false;

		if (!recheck) renew = false;

		try {
			const reply = await procedure<api.ApplicationsInput, api.ApplicationsOutput>(
				api.ApplicationsNsid,
				input,
				signal,
				input.actor
			);

			if (signal.aborted) return;

			if (
				reply.world !== input.world ||
				(reply.draft && input.action !== 'status') ||
				!matchesView(reply, input.action === 'list')
			) {
				staged = undefined;

				if (result && !queue) suspended = true;
				else retry = undefined;
				issue = 'We couldn’t verify these applications.';

				return;
			}

			if (recheck) {
				checkedPage = pageAtStart;
				renew = false;
				resume(reply);

				return;
			}

			retry = undefined;
			conflict = false;

			if (input.member) {
				// A retried decision can return a newer application or no application at all.
				const current = reply.applications.find((app) => app.member === input.member);

				// A reviewer loses access to terminal decisions, including on retry.
				if (reply.reviewer && !current)
					decision = 'Decision recorded. Refresh to see the current queue.';
				else if (input.action === 'accept' && current?.status === 'accepted')
					decision = 'Player admitted.';
				else if (input.action === 'decline' && current?.status === 'declined')
					decision = 'Application declined.';
				else if (input.action === 'revise' && current?.status === 'revise')
					decision = 'Changes requested.';
				else decision = 'The application changed. Refresh applications to see the latest decision.';
			} else {
				// A tab can outlive a submission or the reviewer's access to it.
				if (
					staged &&
					!reply.applications.some(
						(app) => app.member === staged?.member && app.version === staged.version
					)
				) {
					staged = undefined;
					issue =
						'The application you were reviewing is no longer on this page. Your note was not sent.';
				}

				checkedPage = pageAtStart;
				editor++;
				result = reply;
			}
		} catch (error) {
			if (signal.aborted) return;
			const code = error instanceof XrpcError ? error.error : '';
			const refused = error instanceof XrpcError && [401, 403, 404].includes(error.status);

			if (recheck || (refused && !queue && result)) {
				suspended = true;
				renew = code === 'OAuthSessionRequired';

				if (!renew) issue = 'We couldn’t confirm access to your application.';
			} else if (code === 'Conflict') {
				retry = undefined;
				conflict = true;
				issue = input.reviewRevision
					? 'The application or reviewers changed. Refresh and review who can see your answers.'
					: 'The World, invitation or application changed. Refresh before trying again.';
			} else if (code === 'InvalidRequest') {
				retry = undefined;
				issue = queue
					? 'Refresh applications and check your decision.'
					: 'Check your answers and try again.';
			} else if (refused) {
				staged = undefined;
				result = undefined;
				retry = undefined;
				reviewing = false;
				renew = code === 'OAuthSessionRequired';

				if (!renew)
					issue =
						'This account can’t access these applications. Check that you’re signed in with the right account.';
			} else if (input.op) {
				issue = 'We couldn’t confirm the change. Retry the same request or refresh to check.';
				retry = input;
			} else {
				result = undefined;
				issue = 'We couldn’t load applications. Please try again.';
			}
		} finally {
			if (!signal.aborted) busy = false;
		}
	}
</script>

<svelte:document
	onvisibilitychange={() => {
		if (document.hidden) conceal();
	}}
/>
<svelte:window
	onpagehide={lock}
	onpageshow={(event) => {
		if (event.persisted) location.reload();
	}}
/>

<section aria-label={queue ? 'Applications' : 'Your application'} aria-busy={busy}>
	{#if queue}<h2>Applications</h2>{/if}
	{#if result}
		{#key editor}
			{@const readOnly =
				(pageStatus.archived && checkedPage !== pageStatus) ||
				result.details.config?.archived === true}
			<fieldset disabled={busy || !!retry || conflict}>
				{#if player === undefined || reviewing}
					<ApplicationReview bind:staged {canLeave} {result} {send} archived={readOnly} />
				{:else}
					<Application
						bind:this={applicant}
						{suspended}
						{result}
						{player}
						{actor}
						{send}
						{conflict}
						uncertain={!!retry}
						archived={readOnly}
					/>
				{/if}
			</fieldset>
		{/key}
	{/if}
	{#if decision}<p role="status">{decision}</p>{/if}
	{#if busy}<p role="status">Checking applications…</p>{/if}
	{#if issue}<p role="alert">{issue}</p>{/if}
	{#if stale}
		<div>
			<button
				class="m-button m-button--variant_outline"
				type="button"
				onclick={() => location.reload()}>Reload</button
			>
		</div>
	{:else if suspended}
		{#if renew}
			<a
				class="m-button m-button--variant_text"
				href={resolve('/w/[world]/apply', { world: encodeURIComponent(world) })}
				target="_blank"
				rel="noopener noreferrer">Update permissions in another tab</a
			>
		{/if}
		<div>
			<button
				class="m-button m-button--variant_outline"
				type="button"
				disabled={busy}
				onclick={() => request({ actor, world, action: 'status' }, pending.signal, true)}
				>Check application access</button
			>
		</div>
	{:else if renew}
		<p>Update permissions to check applications.</p>
		<RenewSession {actor} />
	{:else if !result || conflict || retry}
		<div>
			{#if retry}
				{@const input = retry}
				<button
					class="m-button m-button--variant_outline"
					type="button"
					disabled={busy}
					onclick={() => request(input, pending.signal)}>Retry change</button
				>
			{/if}
			{#if conflict && !queue}<a
					class="m-button m-button--variant_text"
					href={resolve('/w/[world]/members', { world: encodeURIComponent(world) })}
					>Check invitations</a
				>{/if}
			<button
				class="m-button m-button--variant_text"
				type="button"
				disabled={busy}
				onclick={() => {
					if (staged) void request({ actor, world, action: 'list', cursor }, pending.signal);
					else if ((!result && !retry) || window.confirm('Refresh and discard any unsent changes?'))
						send({ action: queue ? 'list' : 'status' });
				}}><span class="m-icon" aria-hidden="true">refresh</span>Refresh applications</button
			>
		</div>
	{/if}
</section>

<style>
	section,
	fieldset {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 22px;
		min-width: 0;
		overflow-wrap: anywhere;
	}
	h2 {
		font: var(--display-weight) calc(26px * var(--display-adjust, 1))/1.15 var(--font-display);
	}
	div {
		display: flex;
		gap: 8px;
		align-items: center;
		flex-wrap: wrap;
	}
</style>
