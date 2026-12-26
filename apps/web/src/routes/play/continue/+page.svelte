<script lang="ts">
	import { invalidateAll, replaceState } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { flushSync, onDestroy, onMount, tick } from 'svelte';
	import Membership from '#lib/components/Membership.svelte';
	import WorldManager from '#lib/world-management/WorldManager.svelte';
	import MemberCharacters from '#lib/member-play/MemberCharacters.svelte';
	import MemberWorlds from '#lib/member-play/MemberWorlds.svelte';
	import MemberSceneOpen from '#lib/member-play/MemberSceneOpen.svelte';
	import { opening } from '#lib/member-play/attempt.js';
	import { reenterMembersWorld } from '#lib/world-creation/members-world-api.js';
	import { XrpcError } from '#lib/api.js';
	import {
		changeMemberChoice,
		openMemberScene,
		type HostedWorld,
		decodeMemberSceneStatus,
		followMemberConsent,
		readMemberScene,
		selectMemberRoster,
		startRosterConsent,
		directoryEntries,
		type DirectoryEntry,
		type MemberDirectory,
		type MemberSceneChoice,
		type MemberSceneOpening,
		type MemberScenePage,
		type MemberSceneStatus,
		type Place
	} from '#lib/member-play/api.js';
	import MemberPostControls from '#lib/member-play/MemberPostControls.svelte';
	import MemberSceneThread from '#lib/member-play/MemberSceneThread.svelte';
	import { world } from '#lib/motet/world.js';
	import { worldHandle, worldLabel } from '#lib/motet/world-name.js';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();

	let choice = $state.raw<MemberSceneChoice | null>(null);
	let directory = $state<MemberDirectory | null>(null);
	let worldInput = $state('');
	let invitationActor = $state('');
	let membership = $state('');
	let roster = $state<Membership>();
	let membersOnly = $state<boolean>();
	let archived = $state(false);
	const privatePlay = $derived(data.memberPlayEnabled && data.memberPlay === 'available');
	let selectedWorld = $state.raw<HostedWorld>();
	let canOpen = $state(false);
	let manage = $state(false);
	let characters = $state.raw<{ actor: string; world: string }>();
	let sheets = $state<MemberCharacters>();
	let manager = $state<WorldManager>();
	let sceneSetup = $state<MemberSceneOpen>();
	let openingAttempt = $state<string | null>(null);
	let opened = $state.raw<MemberSceneChoice>();
	let labels = $state.raw<DirectoryEntry[]>([]);
	let rosterApproval = $state('');
	let sceneApproval = $state(false);
	let composer = $state<MemberPostControls>();
	let scene = $state.raw<MemberScenePage | null>(null);

	const canPreparePosting = $derived(
		data.postingAvailable &&
			scene &&
			!scene.archived &&
			choice?.purpose === 'read' &&
			choice.status === 'ready'
	);

	let laterPage = $state(false);
	let pausedSelection = $state<string>();
	let busy = $state(false);
	const worldBusy = $derived(busy || !!sceneSetup?.isBusy());
	let issue = $state('');
	let hidden = $state(false);
	let keepDraft = $state(false);
	let showDraft = $state(false);
	let notice = $state('');
	let main = $state<HTMLElement | null>(null);
	let active = true;
	let sceneGeneration = 0;

	const pageRef = { world: 'motet' };

	const directoryNote: Record<MemberDirectory, string> = {
		empty: 'No scenes yet.',
		sole: '',
		multiple: 'No unique directory labels. Ask the owner about sharing scenes.',
		incomplete: 'We couldn’t check the full scene directory.'
	};

	function forgetScene(): void {
		pausedSelection = undefined;
		scene = null;
		laterPage = false;
		sceneApproval = false;
	}

	function canLeaveWorld(): boolean {
		return !worldBusy && (!sceneSetup || sceneSetup.canLeave());
	}

	function forgetWorld(keepSheet = false): void {
		forgetScene();
		worldInput = '';
		invitationActor = '';
		membership = '';
		archived = false;
		membersOnly = undefined;
		selectedWorld = undefined;

		if (!keepSheet) characters = undefined;
		manage = false;
		canOpen = false;
		labels = [];
		rosterApproval = '';
		directory = null;
	}

	$effect(() => {
		// New page data can belong to the next account. Only a reload opens this view again.
		if (hidden) return;

		// Fresh AppView status may only prepare a visible choice, never take it.
		openingAttempt = data.session ? opening.read(data.session.did) : null;
		choice = data.session && privatePlay ? data.pending : null;
		forgetWorld();
	});

	onMount(() => {
		const url = new URL(location.href);
		const outcome = url.searchParams.get('consent');

		if (url.searchParams.has('consent') || url.searchParams.has('consentAttempt')) {
			replaceState(resolve('/play/continue'), {});

			if (outcome === 'denied' || outcome === 'retry') notice = 'Approval didn’t complete.';
			else if (outcome === 'granted' && !data.pending)
				notice = 'Approval received. Choose your World again.';
		}

		const controller = new AbortController();
		const { signal } = controller;
		window.addEventListener('motet:stale-account', () => hidePrivateView(true), { signal });
		window.addEventListener('motet:leaving-account', () => hidePrivateView(), { signal });

		return () => controller.abort();
	});

	onDestroy(() => {
		active = false;
	});

	// Another tab can change the account without asking about this draft. Keep the text out
	// of sight until the account guard confirms the same writer and they ask for it.
	function hidePrivateView(keep = false): void {
		active = false;
		flushSync(() => {
			if (keep) composer?.recoverText();
			keepDraft = keep && !!composer;
			showDraft = false;
			hidden = true;
			busy = false;
			issue = '';
			notice = '';
			forgetWorld(keep && sheets?.suspend());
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

	function selectWorld(item: HostedWorld): void {
		if (busy || !data.session || !active) return;
		issue = '';
		notice = '';
		worldInput = item.did;
		selectedWorld = item;
		invitationActor = data.session.did;
		focusHeading();
	}

	function setMembership(status: string, policy?: boolean, readOnly = false): void {
		archived = readOnly;
		membership = status;
		// Older tenors only report policy in the directory. A DID alone tells us nothing.
		membersOnly =
			status === 'owner' || status === 'member' || status === 'invited'
				? (policy ?? selectedWorld?.membersOnly)
				: undefined;

		if (status !== 'owner' || !membersOnly) canOpen = false;
	}

	async function checkOpeningAccess(): Promise<void> {
		const did = worldInput;

		if (archived || roster?.isBusy() || membership !== 'owner' || !membersOnly || !privatePlay)
			return;
		const actor = data.session?.did;
		const result = await reenterMembersWorld(did, 'play');

		if (
			!active ||
			actor !== data.session?.did ||
			worldInput !== did ||
			archived ||
			membership !== 'owner' ||
			!membersOnly ||
			!privatePlay ||
			followMemberConsent(result.authorizeUrl)
		)
			return;

		if (result.did !== did || result.access !== 'member' || result.sceneRead !== 'membersOnly')
			throw new Error('Unconfirmed World');
		canOpen = true;
	}

	function clearOpening(actor: string, attempt: string) {
		if (opening.read(actor) === attempt) opening.write(actor, null);
		openingAttempt = null;
		opened = undefined;
	}

	async function retryOpening(selected: MemberSceneChoice): Promise<void> {
		const actor = data.session?.did;
		const attempt = openingAttempt;

		if (!actor || !attempt || choice !== selected || selected.status !== 'opening') return;
		let result: MemberSceneOpening;

		try {
			// The tab hint may predate the current opening in another tab.
			result = await openMemberScene(actor, attempt, selected.id);
		} catch (error) {
			if (!(error instanceof XrpcError && error.status === 404 && error.error === 'NotFound'))
				throw error;

			if (!active || choice !== selected || actor !== data.session?.did) return;
			clearOpening(actor, attempt);
			choice = null;
			forgetWorld();
			issue = 'This request changed or expired. Check your scenes before opening another.';
			focusHeading();

			return;
		}

		if (!active || choice !== selected || actor !== data.session?.did) return;

		if (result.opened !== true) throw new Error('Unconfirmed opening');

		// The scene can open even if the request expired before it could be selected.
		opened = selected;
		const next = decodeMemberSceneStatus({ pending: result.pending ?? null })?.pending;

		if (
			result.continuation !== 'selected' ||
			next?.id !== selected.id ||
			next.purpose !== 'read' ||
			next.status !== 'selected'
		)
			return;

		clearOpening(actor, attempt);
		choice = next;
		focusHeading();
	}

	async function enterWorld(findScenes: boolean): Promise<void> {
		const did = worldInput.trim();

		if (!/^did:plc:[2-7a-z]{24}$/.test(did)) {
			issue = 'Enter the World DID you were given.';

			return;
		}

		if (!findScenes || !privatePlay) {
			worldInput = did;
			invitationActor = data.session?.did ?? '';
			focusHeading();

			return;
		}

		await checkWorld(did);
	}

	async function checkWorld(did: string, labelChoice?: string): Promise<void> {
		const actor = data.session?.did;

		forgetWorld();

		try {
			const result = await selectMemberRoster(did, labelChoice);

			if (!active || !privatePlay || actor !== data.session?.did) return;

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
			if (!active || !privatePlay || actor !== data.session?.did) return;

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
		if (!canPreparePosting || choice !== selected) return;
		let reply: MemberSceneStatus;

		try {
			reply = await changeMemberChoice('preparePost', selected);
		} catch (error) {
			if (!active || choice !== selected) return;

			if (error instanceof XrpcError && expireScene(selected.id, error.error)) return;
			throw error;
		}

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
		if (choice !== selected || (composer && !composer.canLeave())) return;
		const actor = data.session?.did;
		const attempt = openingAttempt;

		try {
			const reply = await changeMemberChoice('cancel', selected);

			if (reply.pending !== null) throw new Error('Unconfirmed cancellation');
		} catch (error) {
			if (!(error instanceof XrpcError && error.status === 404 && error.error === 'NotFound'))
				throw error;

			if (!active || choice !== selected) return;

			if (selected.status === 'opening') {
				issue = 'This request changed or expired. Check its status.';

				return;
			}

			issue = 'This request is no longer available. Check member access again.';
		}

		if (!active || choice !== selected || actor !== data.session?.did) return;

		if (selected.status === 'opening' && actor && attempt) clearOpening(actor, attempt);
		choice = null;
		forgetWorld();
		focusHeading();
	}

	function expireScene(id: string, code: string): boolean {
		if (
			choice?.id !== id ||
			!['NotFound', 'ConsentRequired', 'AuthRequired', 'NotSupported'].includes(code)
		)
			return false;

		if (choice.purpose === 'post') composer?.recoverText();
		choice = null;
		forgetWorld();

		if (!composer?.recovering())
			issue = 'Scene access could not be confirmed. Check member access again.';
		focusHeading();

		return true;
	}

	function pauseScene() {
		forgetScene();

		if (choice?.purpose === 'post') pausedSelection = choice.id;
	}

	async function viewScene(selected: MemberSceneChoice, after?: Place): Promise<void> {
		if (selected.status === 'selected') {
			sceneApproval = true;
			focusHeading();

			return;
		}

		if (selected.status !== 'ready' || document.hidden) return;
		const generation = sceneGeneration;

		try {
			const result = await readMemberScene(selected.id, after);

			if (!active || choice !== selected || generation !== sceneGeneration) return;
			scene = result;
			pausedSelection = undefined;
			laterPage = after !== undefined;
			focusHeading();
		} catch (error) {
			if (!active || choice !== selected || generation !== sceneGeneration) return;
			const code = error instanceof XrpcError ? error.error : '';

			if (expireScene(selected.id, code)) return;
			pauseScene();

			if (code === 'ContinuationInUse') {
				issue = 'Another member access request is in progress.';
			} else {
				issue = 'We couldn’t load the scene. Try again later.';
			}

			focusHeading();
		}
	}
</script>

<svelte:head><title>Member access · Motet</title></svelte:head>
<svelte:document
	onvisibilitychange={() => {
		// The account guard checks identity on return, not current scene access.
		if (document.hidden && choice?.status === 'ready') {
			sceneGeneration++;
			flushSync(pauseScene);
		}
	}}
/>
<svelte:window
	onpagehide={() => hidePrivateView()}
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
		aria-busy={worldBusy}
	>
		{#if hidden}
			<h1 class="m-world__sceneTitle">Member access</h1>
			<p role="alert">Reload to check your account.</p>
			<button
				class="m-button m-button--variant_outline"
				type="button"
				onclick={() => location.reload()}>Reload</button
			>
			{#if keepDraft && !showDraft && composer?.recovering()}
				<button
					class="m-button m-button--variant_text"
					type="button"
					onclick={() => (showDraft = true)}>Show draft text</button
				>
			{/if}
		{:else if scene && choice && data.session}
			{@const selected = choice}
			<MemberSceneThread
				actor={data.session.did}
				{scene}
				{laterPage}
				{busy}
				onback={() => {
					if (composer && !composer.canLeave()) return;
					forgetScene();
					focusHeading();
				}}
				onpage={(after) => run(() => viewScene(selected, after))}
			/>
			{#if canPreparePosting}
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
					{directory !== null
						? 'World scenes'
						: selectedWorld
							? worldLabel(selectedWorld)
							: 'Member access'}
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
			{:else if !data.memberPlayEnabled}
				<p>Member access isn’t available here.</p>
			{:else if composer?.recovering()}
				<p role="alert">Scene access could not be confirmed.</p>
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
					<p>
						{opened === selected
							? 'Scene opened. We couldn’t get it ready to view.'
							: 'Scene opening hasn’t been confirmed.'}
					</p>
					{#if openingAttempt}
						<button
							class="m-button m-button--variant_outline"
							type="button"
							disabled={busy}
							onclick={() => run(() => retryOpening(selected))}>Retry the same opening</button
						>
					{:else}
						<p>Check the request in the tab where you started it.</p>
					{/if}
					<button
						class="m-button m-button--variant_outline"
						type="button"
						onclick={() => run(invalidateAll)}
						disabled={busy}>Check status</button
					>
					<p class="m-field__help">Cancelling this request won’t undo a scene opening.</p>
				{:else}
					<p>Approval didn’t complete.</p>
				{/if}
				<button
					class="m-button m-button--variant_text"
					type="button"
					onclick={() => run(() => cancelChoice(selected))}
					disabled={busy}>Cancel request</button
				>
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
			{:else if characters}
				<!-- Keep a paused editor mounted outside the World navigation. -->
			{:else if manage && invitationActor === data.session.did && membership === 'owner' && membersOnly && privatePlay}
				<button
					class="m-button m-button--variant_text"
					type="button"
					onclick={() => {
						if (manager && !manager.canLeave()) return;
						setMembership('');
						manage = false;
						focusHeading();
					}}
				>
					<span class="m-icon" aria-hidden="true">arrow_back</span> Back to World
				</button>
				<div class="private-manager">
					<WorldManager bind:this={manager} world={worldInput} actor={data.session.did} />
				</div>
			{:else if invitationActor === data.session.did}
				{@const target = worldInput}
				{@const handle = selectedWorld && worldHandle(selectedWorld)}
				{#if selectedWorld?.displayName && handle}<p class="m-field__help">
						@{handle}
					</p>{/if}
				{#if membersOnly === false}
					<a
						class="m-button m-button--variant_filled"
						href={resolve('/w/[world]', { world: encodeURIComponent(worldInput) })}
						>View public World</a
					>
				{:else if membersOnly === true && privatePlay && (membership === 'owner' || membership === 'member')}
					<button
						class="m-button m-button--variant_filled"
						type="button"
						disabled={worldBusy}
						onclick={() => {
							if (canLeaveWorld()) void run(() => checkWorld(worldInput));
						}}>Find scenes</button
					>
					<button
						class="m-button m-button--variant_outline"
						type="button"
						disabled={worldBusy || roster?.isBusy()}
						onclick={() => {
							if (!canLeaveWorld()) return;
							canOpen = false;
							characters = { actor: invitationActor, world: worldInput };
							focusHeading();
						}}><span class="m-icon" aria-hidden="true">person</span>Characters</button
					>
					{#if membership === 'owner'}
						<button
							class="m-button m-button--variant_outline"
							type="button"
							disabled={worldBusy}
							onclick={() => {
								if (!canLeaveWorld()) return;
								canOpen = false;
								manage = true;
								focusHeading();
							}}><span class="m-icon" aria-hidden="true">tune</span>Manage World</button
						>
						{#if archived}<p>This World is archived.</p>{/if}
						{#if canOpen}
							<!-- An archive must not unmount a draft or an unconfirmed opening. -->
							<fieldset class="scene-setup" disabled={archived}>
								<MemberSceneOpen
									bind:this={sceneSetup}
									actor={data.session.did}
									world={worldInput}
									onrecheck={() => run(checkOpeningAccess)}
								/>
							</fieldset>
							<button
								type="button"
								class="m-button m-button--variant_text"
								disabled={worldBusy}
								onclick={() => {
									if (!canLeaveWorld()) return;
									canOpen = false;
									focusHeading();
								}}>Close scene setup</button
							>
						{:else if !archived}
							<button
								type="button"
								class="m-button m-button--variant_outline"
								disabled={busy || roster?.isBusy()}
								onclick={() => run(checkOpeningAccess)}>Check access to open scenes</button
							>
						{/if}
					{/if}
				{:else if membership === 'owner' || membership === 'member'}
					<p>
						{membersOnly === true
							? 'Members-only scenes are unavailable.'
							: 'We couldn’t check who can read scenes. Refresh membership to try again.'}
					</p>
				{/if}
				{#key `${target}/${invitationActor}`}
					<Membership
						bind:this={roster}
						disabled={canOpen || (membership === 'owner' && busy)}
						world={target}
						actor={data.session.did}
						onstatus={(status, policy, readOnly) => {
							if (invitationActor !== data.session?.did || worldInput !== target) return;
							setMembership(status, policy, readOnly);
						}}
					/>
				{/key}
				<button
					class="m-button m-button--variant_text"
					type="button"
					disabled={worldBusy}
					onclick={() => {
						if (!canLeaveWorld()) return;
						forgetWorld();
						focusHeading();
					}}>Back to member access</button
				>
			{:else}
				{#if !privatePlay}
					<p>
						{data.memberPlay === 'off'
							? 'Members-only scenes aren’t available for this account.'
							: 'We couldn’t check access to members-only scenes. Try again later.'}
					</p>
				{/if}
				{#key `${data.session.did}/${data.memberPlay}`}
					<MemberWorlds actor={data.session.did} disabled={busy} onselect={selectWorld} />
				{/key}
				<h2 class="direct">Have a World ID?</h2>
				<form
					method="post"
					onsubmit={(event) => {
						event.preventDefault();
						void run(() => enterWorld(event.submitter?.getAttribute('value') === 'scenes'));
					}}
				>
					<div class="m-field__root">
						<label class="m-field__label" for="member-world">World DID</label>
						<p id="member-world-help" class="m-field__help">
							Enter the ID shared by the owner to check membership and invitations.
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
					<button class="m-button m-button--variant_outline" type="submit" disabled={busy}
						>Check invitations</button
					>
					{#if privatePlay}
						<p class="m-field__help" id="scene-help">
							Already a member? Look for members-only scenes.
						</p>
						<button
							class="m-button m-button--variant_outline"
							type="submit"
							value="scenes"
							aria-describedby="scene-help"
							disabled={busy}>Check member access</button
						>
					{/if}
				</form>
			{/if}
		{/if}
		{#if characters && privatePlay && data.session && data.session.did === characters.actor}
			<MemberCharacters
				bind:this={sheets}
				player={data.session}
				world={characters.world}
				onback={() => {
					setMembership('');
					characters = undefined;
					focusHeading();
				}}
			/>
		{/if}
		{#if (!hidden || keepDraft) && privatePlay && data.postingAvailable && data.session}
			{@const selected =
				scene && choice?.purpose === 'post' && choice.status === 'ready' ? choice : null}
			<div class="composer" hidden={hidden && !showDraft}>
				{#key data.session.did}
					<MemberPostControls
						bind:this={composer}
						actor={data.session.did}
						selection={selected?.id ?? null}
						archived={scene?.archived}
						memberRoles={scene?.memberRoles}
						{pausedSelection}
						onsenderror={expireScene}
						onrefresh={selected ? () => run(() => viewScene(selected)) : undefined}
					/>
				{/key}
			</div>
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
	.member-page:has(.private-manager) {
		max-width: 1160px;
	}
	.private-manager,
	.member-page > :global(.m-world__stream) {
		width: 100%;
		min-width: 0;
	}
	.scene-setup,
	.composer:not([hidden]) {
		display: contents;
	}
	.direct {
		margin-top: 8px;
		font: 600 16px/24px var(--font-ui);
	}
	form {
		display: grid;
		gap: 16px;
		justify-items: start;
		width: min(100%, 30rem);
		grid-template-columns: minmax(0, 1fr);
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
