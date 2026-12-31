<script lang="ts">
	import { resolve } from '$app/paths';
	import { flushSync, onMount, untrack } from 'svelte';
	import {
		at_motet_pilot_gmroles as api,
		type at_motet_pilot_characterreview as review,
		type at_motet_pilot_worldmoderation as moderation
	} from '@motet/lexicons';
	import { procedure, XrpcError } from '#lib/api.js';
	import { subscribeAccounts } from '#lib/components/accounts.js';
	import RenewSession from '#lib/components/RenewSession.svelte';
	import { guardProse } from '#lib/member-play/leave.js';
	import ReviewDesk from '#lib/character-review/ReviewDesk.svelte';
	import GmRoles, { describe, sameDuties } from './GmRoles.svelte';
	import GmScenes from './GmScenes.svelte';
	import WorldModeration from './WorldModeration.svelte';

	let {
		actor,
		world,
		owner = false,
		membersOnly = false,
		onDenied,
		openScenes,
		openLore,
		applications,
		invitations,
		pending = $bindable(),
		reviewPending = $bindable(),
		moderationPending = $bindable()
	}: {
		actor: string;
		world: string;
		owner?: boolean;
		membersOnly?: boolean;
		onDenied?: (status: number, code: string) => void;
		openScenes?: () => void;
		openLore?: () => void;
		applications?: () => void;
		invitations?: () => void;
		pending?: api.GmRolesInput;
		reviewPending?: review.CharacterReviewInput;
		moderationPending?: moderation.WorldModerationInput;
	} = $props();

	const scope = untrack(() => ({ actor, world, membersOnly }));

	const sameScope = $derived(
		actor === scope.actor && world === scope.world && membersOnly === scope.membersOnly
	);

	let status = $state.raw<api.GmRolesOutput>();

	type Panel = 'desk' | 'roles' | 'characters' | 'moderation';

	let panel = $state<Panel>('desk');
	let characters = $state<ReviewDesk>();
	let moderator = $state<WorldModeration>();
	let request = $state.raw<AbortController>();
	let paused = $state<'tab' | 'panel' | 'switch'>();
	let issue = $state('');
	let notice = $state('');
	let renew = $state(false);
	let stale = $state(false);

	const confirmLeave = guardProse(
		() => !!pending || !!moderationPending || (!characters && !!reviewPending)
	);

	export function isBusy() {
		return !!request || !!characters?.isBusy() || !!moderator?.isBusy();
	}

	export function canLeave() {
		return !isBusy() && confirmLeave() && (characters?.canLeave() ?? true);
	}

	function conceal() {
		request?.abort();
		request = undefined;
		status = undefined;
		renew = false;
		issue = '';
		notice = '';
	}

	export function pause() {
		paused = 'panel';
		conceal();
	}

	export function resume() {
		if (stale || document.hidden || !paused) return;
		paused = undefined;
		refresh();
	}

	function discard() {
		pending = undefined;
		reviewPending = undefined;
		moderationPending = undefined;
		panel = 'desk';
	}

	function lock() {
		conceal();
		discard();
		stale = true;
	}

	function denied(http: number, code: string) {
		conceal();
		discard();
		issue = 'Couldn’t confirm your GM access. Check your account and membership.';

		if (http === 401 && !onDenied) window.dispatchEvent(new Event('motet:stale-account'));
		else onDenied?.(http, code);
	}

	function refresh() {
		void send({ ...scope, action: 'status' });
	}

	async function send(input: api.GmRolesInput) {
		if (stale || request || paused || !sameScope || document.hidden) return;

		if (input.actor !== actor || input.world !== world || input.membersOnly !== membersOnly) return;

		if (input.op) {
			if (
				!owner ||
				!status?.owner ||
				!status.members?.some(({ member }) => member === input.member)
			)
				return;

			if (status.archived && input.duties?.length) return;
			// An interrupted save may still commit. Never rebuild it from a refreshed roster.
			pending = input;
		}

		conceal();
		request = new AbortController();
		const { signal } = request;

		try {
			const result = await procedure<api.GmRolesInput, api.GmRolesOutput>(
				api.GmRolesNsid,
				input,
				AbortSignal.any([signal, AbortSignal.timeout(45_000)]),
				actor
			);

			if (signal.aborted || !sameScope) return;

			if (
				result.world !== world ||
				result.actor !== actor ||
				result.membersOnly !== membersOnly ||
				result.owner !== owner ||
				(owner ? !Array.isArray(result.members) : result.members !== undefined) ||
				!Array.isArray(result.duties)
			) {
				denied(403, 'Forbidden');

				return;
			}

			status = result;

			if (reviewPending) panel = 'characters';
			else if (moderationPending) panel = 'moderation';

			if ((panel === 'characters' || panel === 'moderation') && !result.duties.includes(panel))
				discard();

			if (pending) {
				const current = result.members?.find(({ member }) => member === pending?.member);
				panel = 'roles';

				if (input.op) {
					notice =
						current && sameDuties(current.duties, input.duties ?? [])
							? current.duties.length
								? 'GM duties saved.'
								: 'GM duties revoked.'
							: 'Membership or duties changed again. Showing the current list.';
					pending = undefined;
				} else if (!current || (result.archived && pending.duties?.length)) {
					issue = 'This change is no longer available. Check current duties below.';
					pending = undefined;
				}
			}
		} catch (error) {
			if (signal.aborted) return;
			const code = error instanceof XrpcError ? error.error : '';

			if (code === 'OAuthSessionRequired') renew = true;
			else if (error instanceof XrpcError && [401, 403, 404].includes(error.status))
				denied(error.status, code);
			else if (code === 'Conflict' || code === 'InvalidRequest') {
				pending = undefined;
				issue = 'Membership or duties may have changed. Check again before editing.';
			} else
				issue = pending
					? 'Couldn’t confirm the change. Check duties before retrying.'
					: 'Couldn’t check GM duties.';
		} finally {
			if (!signal.aborted) request = undefined;
		}
	}

	function show(next: Panel) {
		if (!canLeave()) return;
		discard();
		panel = next;
		refresh();
	}

	$effect(() => {
		if (!sameScope) lock();
	});

	onMount(() => {
		const events = new AbortController();
		const { signal } = events;
		const leave = () => flushSync(lock);

		for (const name of ['motet:leaving-account', 'pagehide'])
			window.addEventListener(name, leave, { signal });
		window.addEventListener(
			'motet:changing-account',
			() =>
				flushSync(() => {
					if (paused !== 'panel') paused = 'switch';
					conceal();
				}),
			{ signal }
		);
		window.addEventListener('motet:stale-account', () => flushSync(membersOnly ? pause : lock), {
			signal
		});

		const unsubscribe = subscribeAccounts(([current]) => {
			if (current?.did !== actor) leave();
			else if (paused === 'switch') resume();
		});

		if (document.hidden) paused = 'tab';
		else refresh();

		return () => {
			request?.abort();
			events.abort();
			unsubscribe();
		};
	});
</script>

<svelte:document
	onvisibilitychange={() => {
		if (paused === 'panel' || paused === 'switch' || stale) return;
		if (document.hidden)
			flushSync(() => {
				paused = 'tab';
				conceal();
			});
		else resume();
	}}
/>

{#if sameScope && !paused && !stale}
	<div class="desk" aria-busy={!!request} data-sveltekit-preload-data="false">
		{#if issue}<p role="alert">{issue}</p>{/if}
		{#if notice}<p role="status">{notice}</p>{/if}
		{#if request}
			<p role="status">{pending ? 'Checking duties and membership…' : 'Checking GM duties…'}</p>
		{:else if renew}
			<p>Update permissions to check GM duties.</p>
			<RenewSession {actor} />
		{:else if !status}
			<button class="m-button m-button--variant_outline" type="button" onclick={refresh}
				>Check duties</button
			>
		{:else if !status.duties.length}
			<p role="alert">Only the owner can manage this World. You have no GM duties.</p>
			{#if !membersOnly}
				<a
					class="m-button m-button--variant_text"
					href={resolve('/w/[world]/apply', { world: encodeURIComponent(world) })}
					>Check application review access</a
				>
			{/if}
		{:else if status.owner && pending}
			{@const retry = pending}
			<p role="alert">
				This change may already be saved. Retry the same change or keep the current list.
			</p>
			{@const current = status.members?.find(({ member }) => member === retry.member)}
			<p><bdi>{retry.member}</bdi></p>
			<p>Current duties: {describe(current?.duties ?? []) || 'None'}</p>
			<p>Requested duties: {describe(retry.duties ?? []) || 'Revoke all duties'}</p>
			<div class="actions">
				<button class="m-button m-button--variant_filled" type="button" onclick={() => send(retry)}
					>Retry same change</button
				>
				<button
					class="m-button m-button--variant_text"
					type="button"
					onclick={() => (pending = undefined)}>Keep current list</button
				>
			</div>
		{:else if panel === 'roles' && status.owner && status.members}
			<button class="m-button m-button--variant_text" type="button" onclick={() => show('desk')}
				>Back to GM desk</button
			>
			<GmRoles
				{actor}
				candidates={status.members}
				archived={status.archived}
				save={({ member, revision }, duties) =>
					send({ ...scope, action: 'set', member, revision, duties, op: crypto.randomUUID() })}
			/>
		{:else if panel === 'moderation' && status.duties.includes('moderation')}
			<button class="m-button m-button--variant_text" type="button" onclick={() => show('desk')}
				>Back to GM desk</button
			>
			<WorldModeration
				{scope}
				{owner}
				archived={status.archived}
				bind:this={moderator}
				bind:pending={moderationPending}
				onDenied={denied}
			/>
		{:else if panel === 'characters' && status.duties.includes('characters')}
			<button class="m-button m-button--variant_text" type="button" onclick={() => show('desk')}
				>Back to GM desk</button
			>
			<ReviewDesk
				{actor}
				{world}
				members={membersOnly}
				bind:this={characters}
				bind:pending={reviewPending}
				onDenied={(http, code) => {
					if (code !== 'OAuthSessionRequired') denied(http, code);
				}}
			/>
		{:else}
			{#if !owner}<h2>GM desk</h2>
				<p>{describe(status.duties)}</p>{/if}
			{#if status.archived}<p>Archived · Play is paused.</p>{/if}
			<div class="actions">
				{#if owner}
					<button
						class="m-button m-button--variant_outline"
						type="button"
						onclick={() => show('roles')}
						><span class="m-icon" aria-hidden="true">groups</span>Manage co-GMs</button
					>
				{/if}
				{#if status.duties.includes('moderation')}
					<button
						class="m-button m-button--variant_outline"
						type="button"
						onclick={() => show('moderation')}
						><span class="m-icon" aria-hidden="true">gavel</span>World moderation</button
					>
				{/if}
				{#if status.duties.includes('characters')}
					<button
						class="m-button m-button--variant_outline"
						type="button"
						onclick={() => show('characters')}
						><span class="m-icon" aria-hidden="true">badge</span>Character review</button
					>
				{/if}
				{#if membersOnly}
					{#if status.duties.includes('scenes') && openScenes}<button
							class="m-button m-button--variant_outline"
							type="button"
							onclick={openScenes}>Go to scenes</button
						>{/if}
					{#if status.duties.includes('lore') && openLore}<button
							class="m-button m-button--variant_outline"
							type="button"
							onclick={openLore}>Open Lore</button
						>{/if}
				{:else}
					{@const params = { world: encodeURIComponent(world) }}
					{#if status.duties.includes('lore')}
						<a class="m-button m-button--variant_outline" href={resolve('/w/[world]/lore', params)}
							>Open Lore</a
						>
					{/if}
					{#if owner && applications && invitations}
						<button class="m-button m-button--variant_text" type="button" onclick={applications}
							>View applications</button
						>
						<button class="m-button m-button--variant_text" type="button" onclick={invitations}
							>Invitations and reviewers</button
						>
					{:else if !owner}
						<a class="m-button m-button--variant_text" href={resolve('/w/[world]/apply', params)}
							>Check application review access</a
						>
					{/if}
				{/if}
				<button class="m-button m-button--variant_text" type="button" onclick={refresh}
					><span class="m-icon" aria-hidden="true">refresh</span>Refresh duties</button
				>
			</div>
			{#if !membersOnly && status.duties.includes('scenes')}
				<GmScenes {world} {actor} archived={status.archived} />
			{/if}
		{/if}
	</div>
{:else if stale}
	<p role="alert">Reload to check the signed-in account.</p>
{/if}

<style>
	.desk {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 18px;
		overflow-wrap: anywhere;
	}
	.actions {
		display: flex;
		flex-wrap: wrap;
		gap: 8px;
		align-items: center;
	}
	.desk > button,
	.desk > a {
		justify-self: start;
	}
</style>
