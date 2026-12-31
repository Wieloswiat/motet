<script lang="ts">
	import { flushSync, onMount, tick, untrack } from 'svelte';
	import { XrpcError } from '#lib/api.js';
	import { playerDid, playerLabels } from '#lib/components/players.js';
	import RenewSession from '#lib/components/RenewSession.svelte';
	import { clearOnLeave } from '#lib/moderation/api.js';
	import { isOpaqueMemberId } from './api.js';
	import { changedChoices } from './characters.js';
	import { guardProse } from './leave.js';
	import Cast from './scene-management/Cast.svelte';
	import Summary from './scene-management/Summary.svelte';
	import {
		changed,
		changeRequest,
		original,
		sceneEdit,
		type Change,
		type Draft,
		type Request,
		type Scene
	} from './scene-management/edit.js';

	let {
		actor,
		id,
		archived,
		disabled,
		onDenied,
		onArchive,
		onSaved
	}: {
		actor: string;
		id: string;
		archived: boolean;
		disabled: boolean;
		onDenied: (status: number, code: string) => void;
		onArchive: () => void;
		onSaved: () => void;
	} = $props();

	const titles = { set: 'Review cast', close: 'Close scene?', reopen: 'Reopen scene?' };
	const scope = untrack(() => ({ actor, id }));
	const checkScene = { ...scope, action: 'status' };

	const sameScene = $derived(
		actor === scope.actor && id === scope.id && playerDid(actor) && isOpaqueMemberId(id)
	);

	let paused = $state(false);
	let ended = $state(false);
	let busy = $state<'check' | 'save'>();
	let current = $state.raw<Scene>();
	let draft = $state.raw<Draft>();
	let review = $state<Change>();
	let retry = $state.raw<Request>();
	let stale = $state.raw<string[]>([]);
	let handles = $state.raw<Map<string, string>>();
	let issue = $state('');
	let notice = $state('');
	let renew = $state(false);
	let cast = $state<Cast>();
	let heading = $state<HTMLHeadingElement>();
	let toggle = $state<HTMLButtonElement>();
	let controller: AbortController | undefined;
	const session = clearOnLeave(leave);
	const active = $derived(sameScene && !paused && !ended && !archived);
	const locked = $derived(disabled || !!busy || !active);
	const dirty = $derived(!!draft && (changed(draft) || !!cast?.hasEntry()));
	const conflict = $derived(!!current && current.sceneCid !== draft?.base.sceneCid);
	const editing = $derived(active && !!current && !conflict && !review && !retry);

	export const canLeave = guardProse(() => dirty || !!review || !!retry);

	export function isBusy() {
		return !!busy;
	}

	// Keep the draft and any uncertain request only in this mounted editor.
	// Never restore a previous permission result, even for the same account.
	export function suspend() {
		paused = true;
		conceal();
	}

	export function resume() {
		if (sameScene && !document.hidden && !session.aborted) paused = false;
	}

	function conceal() {
		controller?.abort();
		busy = undefined;
		current = undefined;
		handles = undefined;
		review = undefined;
		stale = [];
		issue = '';
		notice = '';
		renew = false;
	}

	function reset() {
		conceal();
		draft = undefined;
		retry = undefined;
	}

	function leave() {
		ended = true;
		reset();
	}

	function archive() {
		suspend();
		onArchive();
	}

	$effect(() => {
		if (!sameScene) leave();
		else if (archived) conceal();
	});

	function focusHeading() {
		void tick().then(() => (heading ?? toggle)?.focus());
	}

	function name(player: string) {
		const label = handles?.get(player);

		return player === actor ? 'You' : label ? `@${label}` : player;
	}

	function cancel() {
		if (locked) return;

		if (
			retry
				? !window.confirm(
						'Stop checking this change? It may still take effect. Check the scene again before making another change.'
					)
				: !canLeave()
		)
			return;
		reset();
		focusHeading();
	}

	function failed(error?: XrpcError, source: 'world' | 'scene' = 'world') {
		conceal();
		const status = error?.status ?? 0;
		const code = error?.error ?? '';

		if (
			status === 401 ||
			code === 'AuthRequired' ||
			status === 404 ||
			code === 'ConsentRequired' ||
			(status === 403 && source === 'world' && code !== 'OAuthSessionRequired')
		) {
			leave();
			onDenied(status, code);
		} else if (code === 'OAuthSessionRequired') {
			renew = true;
			issue = 'Update permissions to manage this scene.';
		} else if (status === 403) {
			// Losing management permission need not mean losing reader access.
			issue = 'Couldn’t confirm permission to manage this scene.';
		} else if (retry) {
			issue = 'We couldn’t confirm this change. Check the scene before retrying.';
		} else if (status === 409 || status === 400) {
			issue = 'Change not accepted. Check the latest cast, membership and character approvals.';
		} else if (status === 501 && code === 'NotSupported') {
			issue = 'Scene management isn’t available here.';
		} else issue = 'Couldn’t verify scene access. Please check again.';
	}

	function reviewChange(action: Change) {
		if (locked || !editing || !draft) return;

		if (action === 'set') {
			if (!cast?.includePlayer() || !changed(draft)) return;
		} else if (dirty || draft.base.closed !== (action === 'reopen')) return;

		void request(checkScene, action);
	}

	function confirmChange() {
		if (locked || !current || !draft || (!review && !retry)) return;

		if (retry) void request(retry);
		else if (review && !conflict && !stale.length) void request(changeRequest(review, draft));
	}

	async function request(input: Request = checkScene, proposal?: Change) {
		if (locked || document.hidden || session.aborted) return;
		const uncertain = !!retry;
		const saving = !!input.op;
		conceal();
		busy = saving ? 'save' : 'check';
		controller = new AbortController();
		const signal = AbortSignal.any([controller.signal, session]);
		const live = () => !signal.aborted && active && !document.hidden;

		// Hiding a tab can interrupt a write after it commits.
		if (saving) retry = input;
		let source: 'world' | 'scene' = 'world';

		try {
			// Read character revisions first. Only the scene check can release the cast.
			if (!retry && draft?.added.length) {
				const missing = await changedChoices(draft.base.world, actor, draft.added, signal, 'edit');

				if (!live()) return;
				stale = missing;
			}

			source = 'scene';
			const result = await sceneEdit(input, signal, draft?.base);

			if (!live()) return;

			if (result.archived) {
				archive();

				return;
			}

			if (saving) {
				reset();
				notice = `Change confirmed. The scene is ${result.closed ? 'closed' : 'open'}.`;
				onSaved();
				focusHeading();

				return;
			}

			current = result;

			if (!draft || (!dirty && !retry)) {
				if (draft && proposal && conflict) {
					issue = 'The scene changed. Review the current cast before choosing again.';
					proposal = undefined;
				}

				draft = original(result);
			}

			if (!retry) {
				if (conflict)
					issue =
						'The scene changed. Compare your unsaved cast with the current one. Nothing was overwritten.';
				else if (!stale.length) review = proposal;

				void playerLabels(
					actor,
					draft.cast.filter((did) => did !== actor),
					signal
				).then((labels) => {
					if (live()) handles = labels;
				});
			}
		} catch (error) {
			if (!live()) return;

			// A later refusal cannot settle a lost first reply.
			if (
				!uncertain &&
				error instanceof XrpcError &&
				((error.status === 400 && error.error === 'InvalidRequest') ||
					(error.status === 409 && error.error === 'Conflict') ||
					(error.status === 501 && error.error === 'NotSupported'))
			)
				retry = undefined;
			failed(error instanceof XrpcError ? error : undefined, source);
		} finally {
			if (live()) busy = undefined;
		}

		focusHeading();
	}

	onMount(() => {
		window.addEventListener('motet:changing-account', () => flushSync(suspend), {
			signal: session
		});
	});
</script>

<svelte:document
	onvisibilitychange={() => {
		if (document.hidden) flushSync(suspend);
	}}
/>

<section aria-label="Scene management" aria-busy={!!busy} class:panel={active && !!current}>
	{#if active}
		{#if busy}
			<p role="status">{busy === 'save' ? 'Saving scene…' : 'Checking scene…'}</p>
		{:else if !current}
			{#if notice}<p role="status">{notice}</p>{/if}
			{#if retry}<p>Unconfirmed change · not sent again automatically.</p>
			{:else if dirty}<p>Unsaved cast changes</p>{/if}
			<div class="actions">
				<button
					class="m-button m-button--variant_outline m-button--size_sm"
					type="button"
					bind:this={toggle}
					{disabled}
					onclick={() => request()}
				>
					<span class="m-icon" aria-hidden="true">tune</span>
					{draft || issue ? 'Check scene access' : 'Manage scene'}
				</button>
				{#if renew}<RenewSession {actor} {disabled} />{/if}
			</div>
		{:else}
			<h2 tabindex="-1" bind:this={heading}>
				{retry
					? 'Unconfirmed change'
					: conflict
						? 'Cast changed'
						: review
							? titles[review]
							: 'Manage scene'}
			</h2>
		{/if}
		{#if issue}<p role="alert">{issue}</p>
		{:else if editing && stale.length}<p role="alert">
				A character changed. Choose the updated character or remove the assignment.
			</p>{/if}
	{/if}

	{#if draft}
		<Cast
			bind:this={cast}
			bind:draft
			bind:stale
			concealed={!editing}
			disabled={locked}
			{name}
			onfailure={failed}
			onArchive={archive}
		/>
	{/if}

	{#if active && current && draft}
		{#if retry}
			<p>
				{retry.action === 'close'
					? 'Closing the scene'
					: retry.action === 'reopen'
						? 'Reopening the scene'
						: 'Saving the cast'} may have succeeded. Retrying won’t apply the change twice.
			</p>
		{:else if conflict}
			<div class="compare">
				<Summary {draft} {name} {stale} label="Unsaved cast" />
				<Summary draft={original(current)} {name} label="Current cast" />
			</div>
		{:else if review === 'set'}
			<Summary {draft} {name} label="Proposed cast" />
			<p>
				Players with assignments must use one of them for in-character posts. This won’t change past
				bylines.
			</p>
		{:else if review === 'close'}
			<p>Members can still read this scene. Nobody can post until you reopen it.</p>
		{:else if review === 'reopen'}
			<p>Cast members can post again. Past posts won’t change.</p>
		{:else}
			<p class="m-field__help" role="status">
				{current.closed ? 'Closed · changes won’t reopen the scene' : 'Open'}{dirty
					? ' · Unsaved cast changes'
					: ''}
			</p>
		{/if}
		<div class="actions">
			{#if retry}
				<button
					type="button"
					class="m-button m-button--variant_filled"
					{disabled}
					onclick={confirmChange}>Retry same change</button
				>
			{:else if conflict}
				<button
					type="button"
					class="m-button m-button--variant_outline"
					{disabled}
					onclick={() => {
						if (!canLeave()) return;
						reset();
						void request();
					}}>Discard changes and reload</button
				>
			{:else if review}
				<button
					type="button"
					class="m-button m-button--variant_filled"
					{disabled}
					onclick={confirmChange}
				>
					{review === 'set' ? 'Save cast' : review === 'close' ? 'Confirm close' : 'Confirm reopen'}
				</button>
				<button
					type="button"
					class="m-button m-button--variant_outline"
					{disabled}
					onclick={() => {
						review = undefined;
						focusHeading();
					}}>Back to editing</button
				>
			{:else}
				<button
					type="button"
					class="m-button m-button--variant_filled"
					disabled={disabled || !dirty}
					onclick={() => reviewChange('set')}>Review cast</button
				>
				<button
					type="button"
					class="m-button m-button--variant_outline"
					disabled={disabled || dirty}
					onclick={() => reviewChange(current?.closed ? 'reopen' : 'close')}
					>{current.closed ? 'Reopen scene' : 'Close scene'}</button
				>
			{/if}
			<button type="button" class="m-button m-button--variant_text" {disabled} onclick={cancel}
				>{retry ? 'Stop checking' : 'Cancel'}</button
			>
		</div>
	{/if}
</section>

<style>
	section {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 12px;
		min-width: 0;
		width: 100%;
		font: var(--text-ui-body);
	}
	section:empty {
		display: none;
	}
	.panel {
		border-block: 1px solid var(--line);
		padding: 20px 0;
	}
	h2 {
		font: 600 20px/26px var(--font-ui);
		scroll-margin-top: calc(var(--chrome-offset, 72px) + 12px);
	}
	h2,
	p {
		margin: 0;
	}
	.actions {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 8px;
	}
	.actions button {
		max-width: 100%;
		height: auto;
		min-height: var(--control-h);
		white-space: normal;
	}
	.compare {
		display: grid;
		grid-template-columns: repeat(auto-fit, minmax(min(100%, 240px), 1fr));
		gap: 16px;
	}
	[role='alert'] {
		color: var(--danger-ink);
	}
</style>
