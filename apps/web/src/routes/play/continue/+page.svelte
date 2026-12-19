<script lang="ts">
	import { invalidateAll, replaceState } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { flushSync, onDestroy, onMount, tick } from 'svelte';
	import Membership from '#lib/components/Membership.svelte';
	import { XrpcError } from '#lib/api.js';
	import {
		changeMemberChoice,
		decodeMemberSceneStatus,
		followMemberConsent,
		readMemberScene,
		selectMemberRoster,
		startRosterConsent,
		directoryEntries,
		type DirectoryEntry,
		type MemberDirectory,
		type MemberSceneChoice,
		type MemberScenePage,
		type Place
	} from '#lib/member-play/api.js';
	import MemberPostControls from '#lib/member-play/MemberPostControls.svelte';
	import MemberSceneThread from '#lib/member-play/MemberSceneThread.svelte';
	import { world } from '#lib/motet/world.js';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();

	let choice = $state.raw<MemberSceneChoice | null>(null);
	let directory = $state<MemberDirectory | null>(null);
	let worldInput = $state('');
	let invitationActor = $state('');
	let labels = $state.raw<DirectoryEntry[]>([]);
	let rosterApproval = $state('');
	let sceneApproval = $state(false);
	let scene = $state.raw<MemberScenePage | null>(null);
	let laterPage = $state(false);
	let busy = $state(false);
	let issue = $state('');
	let notice = $state('');
	let main = $state<HTMLElement | null>(null);
	let active = true;

	const pageRef = { world: 'motet' };

	const directoryNote: Record<MemberDirectory, string> = {
		empty: 'No entries were found in this directory.',
		sole: '',
		multiple: 'This directory found more than one scene. They can’t be selected individually here.',
		incomplete: 'We couldn’t check the full scene directory.'
	};

	function forgetScene(): void {
		scene = null;
		laterPage = false;
		sceneApproval = false;
	}

	function forgetWorld(): void {
		forgetScene();
		worldInput = '';
		invitationActor = '';
		labels = [];
		rosterApproval = '';
		directory = null;
	}

	$effect(() => {
		// Fresh AppView status may only prepare a visible choice, never take it.
		choice = data.session && data.memberPlay === 'available' ? data.pending : null;
		forgetWorld();
	});

	onMount(() => {
		const url = new URL(location.href);
		const outcome = url.searchParams.get('consent');

		if (url.searchParams.has('consent') || url.searchParams.has('consentAttempt')) {
			replaceState(resolve('/play/continue'), {});

			if (outcome === 'denied' || outcome === 'retry') notice = 'Approval didn’t complete.';
			else if (outcome === 'granted' && !data.pending)
				notice = 'Enter the World DID again to check access.';
		}
	});

	onDestroy(() => {
		active = false;
	});

	function hidePrivateView(): void {
		active = false;
		flushSync(() => {
			forgetWorld();
			choice = null;
		});
	}

	function focusHeading(): void {
		void tick().then(() => main?.querySelector<HTMLElement>('[data-member-heading]')?.focus());
	}

	async function run(action: () => Promise<void>): Promise<void> {
		if (busy || !active) return;

		busy = true;
		issue = '';
		notice = '';

		try {
			await action();
		} catch {
			if (active) issue = 'We couldn’t complete that step. Try again.';
		} finally {
			if (active) busy = false;
		}
	}

	async function enterWorld(checkInvitations: boolean): Promise<void> {
		const did = worldInput.trim();

		if (!/^did:plc:[2-7a-z]{24}$/.test(did)) {
			issue = 'Enter the World DID you were given.';

			return;
		}

		if (checkInvitations) {
			worldInput = did;
			invitationActor = data.session?.did ?? '';
			focusHeading();

			return;
		}

		await checkWorld(did);
	}

	async function checkWorld(did: string, labelChoice?: string): Promise<void> {
		const actor = data.session?.did;

		if (labelChoice !== undefined) forgetWorld();

		try {
			const result = await selectMemberRoster(did, labelChoice);

			if (!active || actor !== data.session?.did) return;

			const pending = decodeMemberSceneStatus({ pending: result.pending ?? null })?.pending;

			if (
				!Object.hasOwn(directoryNote, result.directory) ||
				(labelChoice !== undefined && result.directory !== 'sole') ||
				(result.directory === 'sole' && !pending)
			)
				throw new Error('Unconfirmed directory');

			forgetWorld();

			if (result.directory === 'multiple' && result.choices?.length) {
				labels = directoryEntries(result.choices);
				worldInput = did;
			}

			directory = result.directory;

			if (result.directory === 'sole' && pending) choice = pending;
			focusHeading();
		} catch (error) {
			if (!active || actor !== data.session?.did) return;

			const fault = error instanceof XrpcError ? error : null;

			if (fault?.status === 403 && fault.error === 'ConsentRequired') {
				rosterApproval = did;
				focusHeading();
			} else if (fault?.status === 404 && fault.error === 'NotFound') {
				issue = labelChoice
					? 'This scene is no longer available. Check member access again.'
					: 'Member access could not be confirmed for that World.';
			} else if (fault?.status === 409 && fault.error === 'ContinuationInUse') {
				issue = 'Finish or cancel your other member access request before trying again.';
			} else {
				issue = 'We couldn’t check member access. Try again later.';
			}
		}
	}

	async function approveRoster(did: string): Promise<void> {
		const reply = await startRosterConsent(did);

		if (!active || followMemberConsent(reply.authorizeUrl)) return;
		await checkWorld(did);
	}

	async function approveScene(selected: MemberSceneChoice): Promise<void> {
		const reply = await changeMemberChoice('consent', selected);

		if (!active || followMemberConsent(reply.authorizeUrl)) return;
		const status = decodeMemberSceneStatus(reply);

		if (!status?.pending) throw new Error('Unconfirmed approval');
		choice = status.pending;
		sceneApproval = false;
		focusHeading();
	}

	async function preparePosting(selected: MemberSceneChoice): Promise<void> {
		const reply = await changeMemberChoice('preparePost', selected);

		if (!active || choice !== selected) return;

		const pending = decodeMemberSceneStatus(reply)?.pending;

		if (
			!pending ||
			pending.purpose !== 'post' ||
			pending.status !== 'selected' ||
			pending.id === selected.id
		)
			throw new Error('Unconfirmed posting choice');

		forgetScene();
		choice = pending;
		sceneApproval = true;
		focusHeading();
	}

	async function cancelChoice(selected: MemberSceneChoice): Promise<void> {
		try {
			await changeMemberChoice('cancel', selected);
		} catch (error) {
			if (!(error instanceof XrpcError && error.status === 404 && error.error === 'NotFound'))
				throw error;

			if (active) issue = 'This request is no longer available. Check member access again.';
		}

		if (!active) return;
		choice = null;
		forgetWorld();
		focusHeading();
	}

	async function viewScene(selected: MemberSceneChoice, after?: Place): Promise<void> {
		if (selected.status === 'selected') {
			sceneApproval = true;
			focusHeading();

			return;
		}

		if (selected.status !== 'ready') return;

		try {
			const result = await readMemberScene(selected.id, after);

			if (!active || choice !== selected) return;
			scene = result;
			laterPage = after !== undefined;
			focusHeading();
		} catch (error) {
			if (!active || choice !== selected) return;
			forgetScene();

			const code = error instanceof XrpcError ? error.error : '';

			if (
				code === 'NotFound' ||
				code === 'ConsentRequired' ||
				code === 'AuthRequired' ||
				code === 'NotSupported'
			) {
				choice = null;
				directory = null;
				issue = 'Scene access could not be confirmed. Check member access again.';
			} else if (code === 'ContinuationInUse') {
				issue = 'Another member access request is in progress.';
			} else {
				issue = 'We couldn’t load the scene. Try again later.';
			}

			focusHeading();
		}
	}
</script>

<svelte:head><title>Member access · Motet</title></svelte:head>
<svelte:window
	onpagehide={hidePrivateView}
	onpageshow={(event) => {
		if (event.persisted) location.reload();
	}}
/>

<div {@attach world(pageRef)} class="m-world__root">
	<main
		class="m-world__page member-page"
		id="main-content"
		tabindex="-1"
		bind:this={main}
		aria-busy={busy}
	>
		{#if scene && choice}
			{@const selected = choice}
			<MemberSceneThread
				{scene}
				{laterPage}
				{busy}
				onback={() => {
					forgetScene();
					focusHeading();
				}}
				onpage={(after) => run(() => viewScene(selected, after))}
			/>
			{#if data.postingAvailable && selected.purpose === 'read' && selected.status === 'ready'}
				<button
					class="m-button m-button--variant_outline"
					type="button"
					onclick={() => run(() => preparePosting(selected))}
					disabled={busy}>Enable posting</button
				>
			{/if}
		{:else}
			<header class="m-world__sceneHeader">
				<h1 class="m-world__sceneTitle" tabindex="-1" data-member-heading>
					{directory !== null ? 'World scenes' : 'Member access'}
				</h1>
			</header>
			{#if data.sessionUnavailable}
				<p>We couldn’t check your sign-in. Try again later.</p>
			{:else if !data.session}
				<p>Sign in to check member access.</p>
				<a
					class="m-button m-button--variant_filled"
					href={resolve('/sign-in?returnTo=%2Fplay%2Fcontinue')}>Sign in</a
				>
			{:else if data.memberPlay !== 'available'}
				<p>
					{data.memberPlay === 'off'
						? 'Member access isn’t available here.'
						: 'Member access checks are unavailable. Try again, or look up a public World.'}
				</p>
			{:else if choice}
				{@const selected = choice}
				{#if directory !== null}<p>Member access confirmed.</p>{/if}
				{#if sceneApproval && selected.status === 'selected'}
					<p>
						{selected.purpose === 'post'
							? 'Allow Motet to read and post to this scene with your account provider.'
							: 'Allow Motet to read this scene with your account provider.'}
					</p>
					<button
						class="m-button m-button--variant_filled"
						type="button"
						onclick={() => run(() => approveScene(selected))}
						disabled={busy}
						>{selected.purpose === 'post'
							? 'Allow reading and posting'
							: 'Allow scene reading'}</button
					>
				{:else if selected.status === 'selected' || selected.status === 'ready'}
					<button
						class="m-button m-button--variant_filled"
						type="button"
						onclick={() => run(() => viewScene(selected))}
						disabled={busy}>View scene</button
					>
				{:else if selected.status === 'authorizing'}
					<p>Approval is still pending.</p>
					<button
						class="m-button m-button--variant_outline"
						type="button"
						onclick={() => run(invalidateAll)}
						disabled={busy}>Check approval</button
					>
				{:else if selected.status === 'opening'}
					<p>Scene opening hasn’t been confirmed. Return to the opening form to check it.</p>
				{:else}
					<p>Approval didn’t complete.</p>
				{/if}
				{#if selected.status !== 'opening'}
					<button
						class="m-button m-button--variant_text"
						type="button"
						onclick={() => run(() => cancelChoice(selected))}
						disabled={busy}>Cancel request</button
					>
				{/if}
			{:else if directory !== null}
				<p>Member access confirmed.</p>
				{#if labels.length}
					<section class="scene-directory" aria-labelledby="shared-scenes">
						<h2 id="shared-scenes">Shared scenes</h2>
						<p class="m-field__help">Only scenes with distinct directory labels are listed.</p>
						{#each labels as entry (entry.choice)}
							<button
								class="m-button m-button--variant_outline"
								type="button"
								disabled={busy}
								onclick={() => run(() => checkWorld(worldInput, entry.choice))}
								>{entry.label}</button
							>
						{/each}
					</section>
				{:else if directoryNote[directory]}<p>{directoryNote[directory]}</p>{/if}
				<button
					class="m-button m-button--variant_text"
					type="button"
					onclick={() => {
						forgetWorld();
						focusHeading();
					}}
					disabled={busy}>Open a different World</button
				>
			{:else if rosterApproval}
				{@const selected = rosterApproval}
				<p>Ask your account provider to let Motet check member access for this World.</p>
				<button
					class="m-button m-button--variant_filled"
					type="button"
					onclick={() => run(() => approveRoster(selected))}
					disabled={busy}>Allow member access check</button
				>
				<button
					class="m-button m-button--variant_text"
					type="button"
					onclick={() => {
						forgetWorld();
						focusHeading();
					}}
					disabled={busy}>Cancel request</button
				>
			{:else if invitationActor === data.session.did}
				<Membership world={worldInput} actor={data.session.did} />
				<button
					class="m-button m-button--variant_outline"
					type="button"
					onclick={() => {
						invitationActor = '';
						focusHeading();
					}}>Back to member access</button
				>
			{:else}
				<p class="m-field__help">
					For an invitation, share your player DID with the owner:<br /><strong
						>{data.session.did}</strong
					>
				</p>
				<form
					method="post"
					onsubmit={(event) => {
						event.preventDefault();
						void run(() => enterWorld(event.submitter?.getAttribute('value') === 'invitations'));
					}}
				>
					<div class="m-field__root">
						<label class="m-field__label" for="member-world">World DID</label>
						<p id="member-world-help" class="m-field__help">
							Use the DID shared by someone in the World.
						</p>
						<div class="m-input__root">
							<input
								id="member-world"
								class="m-input__control"
								bind:value={worldInput}
								aria-describedby="member-world-help"
								autocomplete="off"
								autocapitalize="none"
								spellcheck="false"
								maxlength="32"
								required
								disabled={busy}
							/>
						</div>
					</div>
					<button class="m-button m-button--variant_filled" type="submit" disabled={busy}
						>Check member access</button
					>
					<button
						class="m-button m-button--variant_outline"
						type="submit"
						value="invitations"
						disabled={busy}>Check invitations</button
					>
				</form>
			{/if}
		{/if}
		{#if data.postingAvailable && data.session}
			{@const selected =
				scene && choice?.purpose === 'post' && choice.status === 'ready' ? choice : null}
			{#key data.session.did}
				<MemberPostControls
					selection={selected?.id ?? null}
					onrefresh={selected ? () => run(() => viewScene(selected)) : undefined}
				/>
			{/key}
		{/if}
		{#if notice}<p role="status">{notice}</p>{/if}
		{#if issue}<p role="alert" class="issue">{issue}</p>{/if}
		<a class="m-button m-button--variant_text" href={resolve('/')}>Back to Home</a>
	</main>
</div>

<style>
	.member-page {
		display: grid;
		gap: 16px;
		justify-items: start;
		grid-template-columns: minmax(0, 1fr);
		overflow-wrap: anywhere;
		max-width: 760px;
		padding-top: 28px;
	}
	.member-page > :global(.m-world__stream) {
		width: 100%;
		min-width: 0;
	}
	form {
		display: grid;
		gap: 16px;
		justify-items: start;
		width: min(100%, 30rem);
	}
	form > .m-field__root {
		width: 100%;
	}
	.scene-directory {
		display: grid;
		width: 100%;
		gap: 8px;
	}
	.scene-directory h2 {
		font: 600 18px/24px var(--font-ui);
	}
	.scene-directory button {
		text-align: start;
		justify-content: flex-start;
		white-space: normal;
		height: auto;
		padding-block: 12px;
	}
	.issue {
		color: var(--danger-ink);
	}
</style>
