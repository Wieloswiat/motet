<script lang="ts">
	import { flushSync, onMount } from 'svelte';
	import { XrpcError } from '#lib/api.js';
	import { notation } from '#lib/components/dice.js';
	import RenewSession from '#lib/components/RenewSession.svelte';
	import { activeReader, onSafetyChange } from '#lib/inbox/resource.svelte.js';
	import type { Filters } from '#lib/moderation/api.js';
	import { nextTid } from '#lib/tid.js';
	import {
		sameGrant,
		sameScene,
		sceneTools,
		selection,
		type Change,
		type Grant,
		type Input,
		type Prompt
	} from './api.js';
	import Manager from './Manager.svelte';

	let {
		actor,
		world,
		scene,
		id,
		ic,
		disabled = false,
		managementOnly = false,
		filters,
		playerName,
		npc,
		prompt,
		onnpc,
		onprompt,
		ondenied
	}: {
		actor: string;
		world?: string;
		scene?: string;
		id?: string;
		ic?: boolean;
		disabled?: boolean;
		managementOnly?: boolean;
		filters?: Filters;
		playerName?: (did: string) => string;
		npc?: Grant;
		prompt?: Prompt;
		onnpc?: (next?: Grant, stale?: boolean) => void;
		onprompt?: (next?: Prompt, stale?: boolean) => void;
		ondenied?: (fault: XrpcError) => void;
	} = $props();

	const active = activeReader(() => actor);

	// Private scenes check safety on demand. Public scenes share the reader's
	// check; starting earlier races its arrival and discards a player's choices.
	const scope = $derived(
		active() && (id !== undefined || filters) ? selection(actor, world, scene, id) : undefined
	);

	// Re-rendering the composer can replace its props without changing the scene.
	const identity = $derived(
		scope && JSON.stringify([actor, world, scene, id, managementOnly, filters?.revision])
	);

	let pending = $state.raw<AbortController>();
	let retry = $state.raw<Input>();
	let result = $state.raw<Awaited<ReturnType<typeof sceneTools>>>();
	let initial = $state<string>();
	let issue = $state('');
	let renew = $state(false);
	const expanded = $derived(!!(pending || result || retry || issue || renew));
	const assigned = $derived(result?.status.grants.find((entry) => entry.controller === actor));
	const requested = $derived(result?.status.prompts.find((entry) => entry.target === actor));

	export function isBusy() {
		return !!pending;
	}

	function close() {
		pending?.abort();
		pending = undefined;
		retry = undefined;
		result = undefined;
		initial = undefined;
		issue = '';
		renew = false;
	}

	function clearChoices(stale: boolean) {
		if (npc) onnpc?.(undefined, stale);

		if (prompt) onprompt?.(undefined, stale);
	}

	export function reset() {
		close();
		clearChoices(false);
	}

	function invalidate() {
		close();
		clearChoices(true);
	}

	$effect.pre(() => {
		if (identity) return invalidate;
	});

	onMount(() => onSafetyChange(() => flushSync(invalidate)));

	function failure(input: Input, retryingAssignment: boolean, fault?: XrpcError) {
		clearChoices(true);

		if (fault?.status === 401 || fault?.error === 'AuthRequired') {
			window.dispatchEvent(new Event('motet:stale-account'));
		} else if (fault?.error === 'OAuthSessionRequired') {
			renew = true;
		} else if (fault?.error === 'NotSupported') {
			issue = 'NPCs and roll requests aren’t available here.';
		} else if (
			fault &&
			([403, 404].includes(fault.status) ||
				['ConsentRequired', 'Forbidden', 'NotFound'].includes(fault.error))
		) {
			issue = 'Couldn’t confirm access to this scene.';
			ondenied?.(fault);
		} else if (
			(fault?.status === 409 && !retryingAssignment) ||
			fault?.error === 'InvalidRequest'
		) {
			issue = 'The scene or your choices changed. Refresh before choosing again.';
		} else if (input.op) {
			retry = input;
			issue = 'Couldn’t confirm this change. It may already be saved.';
		} else issue = 'Couldn’t check NPCs or roll requests. Try again.';
	}

	async function request(input: Input) {
		if (!scope || !sameScene(scope, input) || disabled || pending || document.hidden) return;
		const visit = identity;
		// A public card check can conflict before the World sees the operation.
		// That rules out a first assignment, not one whose reply was lost.
		const retryingAssignment = input === retry && input.action === 'assign' && !!input.world;
		close();
		pending = new AbortController();
		const { signal } = pending;
		const current = () => !signal.aborted && !document.hidden && identity === visit;

		try {
			const fresh = await sceneTools(input, signal, filters);

			if (!current()) return;
			result = fresh;
			initial = input.target;

			// A replacement with the same name or dice is still a new choice.
			if (npc && (!assigned || !sameGrant(npc, assigned))) onnpc?.(undefined, true);

			if (
				prompt &&
				(!requested ||
					prompt.target !== actor ||
					prompt.prompt !== requested.prompt ||
					prompt.roll.count !== requested.roll.count ||
					prompt.roll.sides !== requested.roll.sides ||
					prompt.roll.modifier !== requested.roll.modifier)
			)
				onprompt?.(undefined, true);
		} catch (error) {
			if (current())
				failure(input, retryingAssignment, error instanceof XrpcError ? error : undefined);
		} finally {
			if (!signal.aborted) pending = undefined;
		}
	}

	function refresh() {
		if (scope) void request({ ...scope, action: 'status' });
	}

	function change(action: Change) {
		if (!scope || !result || retry || !sameScene(result.status, scope)) return;
		const { sceneCid, revision } = result.status;
		void request({ ...scope, ...action, op: nextTid(), sceneCid, revision });
	}
</script>

{#if scope}
	<div class="tools" aria-busy={!!pending}>
		<div class="row">
			<button
				class="m-button m-button--variant_text m-button--size_sm"
				type="button"
				aria-expanded={expanded}
				disabled={disabled || !!pending || !!retry}
				onclick={() => (expanded ? close() : refresh())}
			>
				<span class="m-icon" aria-hidden="true">casino</span>{expanded
					? 'Hide tools'
					: 'NPCs and roll requests'}
			</button>
			{#if expanded && !pending}
				<button
					class="m-button m-button--variant_text m-button--size_sm"
					type="button"
					{disabled}
					onclick={refresh}>{retry ? 'Check status instead' : 'Refresh tools'}</button
				>
			{/if}
		</div>
		{#if pending}
			<p role="status">Checking NPCs and roll requests…</p>
		{:else if renew}
			<RenewSession {actor} {disabled} />
		{:else if issue}
			<p role="alert">{issue}</p>
			{#if retry}
				{@const attempt = retry}
				<div class="row">
					<button
						class="m-button m-button--variant_outline m-button--size_sm"
						type="button"
						{disabled}
						onclick={() => request(attempt)}>Retry same change</button
					>
				</div>
			{/if}
		{:else if result}
			<section aria-label="NPCs and roll requests" translate="no">
				{#if !managementOnly && assigned}
					{@const grant = assigned}
					<div class="row">
						<button
							class="m-button m-button--variant_outline m-button--size_sm"
							type="button"
							disabled={disabled || !ic}
							onclick={() => onnpc?.(npc ? undefined : grant)}
						>
							{npc ? 'Remove NPC' : 'Use NPC'}: <bdi>{grant.name}</bdi>
						</button>
						<p class="m-field__help">
							{ic
								? 'Use this NPC instead of your character for this post. You’re still the author.'
								: 'Switch to in-character to use this NPC.'}
						</p>
					</div>
				{/if}
				{#if !managementOnly && requested}
					{@const offer = requested}
					<div class="row">
						<button
							class="m-button m-button--variant_outline m-button--size_sm"
							type="button"
							{disabled}
							onclick={() => onprompt?.(prompt ? undefined : offer)}
						>
							{prompt ? 'Remove requested roll' : 'Use roll'}: {notation(offer.roll)}
						</button>
						<button
							class="m-button m-button--variant_text m-button--size_sm"
							type="button"
							{disabled}
							onclick={() => change({ action: 'decline', prompt: offer.prompt })}
							>Decline request</button
						>
					</div>
					<p class="m-field__help">
						This replaces any roll you picked. You can also post without answering.
					</p>
				{/if}
				{#if result.status.canAssign || result.status.canAsk}
					<Manager
						status={result.status}
						safety={result.safety}
						{initial}
						{playerName}
						{disabled}
						{change}
					/>
				{:else if managementOnly || (!assigned && !requested)}
					<p role="status">No NPCs or roll requests available.</p>
				{/if}
			</section>
		{/if}
	</div>
{/if}

<style>
	.tools,
	section {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 8px;
		min-width: 0;
		font: var(--text-ui-body);
		overflow-wrap: anywhere;
	}
	.tools {
		padding: 4px 12px;
	}
	section {
		padding: 12px;
		border: 1px solid var(--line);
		border-radius: var(--radius-md);
		background: var(--surface-raised);
	}
	.row {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 8px;
	}
	p {
		margin: 0;
	}
	.tools :global(button) {
		max-width: 100%;
		min-height: 40px;
		height: auto;
		white-space: normal;
	}
	bdi {
		min-width: 0;
		overflow-wrap: anywhere;
	}
</style>
