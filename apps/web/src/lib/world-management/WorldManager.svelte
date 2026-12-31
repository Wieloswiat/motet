<script lang="ts">
	import {
		at_motet_pilot_manageworld as api,
		type at_motet_pilot_gmroles as roles,
		type at_motet_pilot_characterreview as character,
		type at_motet_pilot_worldmoderation as moderation,
		type at_motet_pilot_worlddefs as defs
	} from '@motet/lexicons';
	import { resolve } from '$app/paths';
	import { flushSync, onDestroy, onMount, tick, untrack } from 'svelte';
	import { MediaQuery } from 'svelte/reactivity';
	import { procedure, XrpcError } from '#lib/api.js';
	import GmDesk from './GmDesk.svelte';
	import NeedsYou from './NeedsYou.svelte';
	import Membership from '#lib/components/Membership.svelte';
	import RenewSession from '#lib/components/RenewSession.svelte';
	import { guardProse } from '#lib/member-play/leave.js';
	import About, { aboutIssue, buildDetails } from './About.svelte';
	import ArchiveWorld from './ArchiveWorld.svelte';
	import DeleteWorld from './DeleteWorld.svelte';
	import ConvertWorld from './ConvertWorld.svelte';
	import WorldAbout from './WorldAbout.svelte';
	import Recruiting, { buildRecruiting, recruitingIssue } from './Recruiting.svelte';
	import CharacterSheet from './CharacterSheet.svelte';
	import { trimFields } from './fields.js';
	import { sheetIssue } from './sheet.js';
	import ThemeEditor from './ThemeEditor.svelte';
	import Applications from './Applications.svelte';
	import Places from './Places.svelte';
	import PlacesAnnouncement from './PlacesAnnouncement.svelte';
	import { buildPlaces, placesIssue } from './places.js';

	// Members-only setup opens just the sheet, without leaving the creation receipt.
	let {
		world,
		actor,
		initialSheet = false,
		membersOnly = initialSheet,
		conversionEnabled = false,
		onSaved,
		onNotOwner,
		openScenes,
		openLore,
		onDenied
	}: {
		world: string;
		actor: string;
		initialSheet?: boolean;
		membersOnly?: boolean;
		conversionEnabled?: boolean;
		onSaved?: () => void;
		onDenied?: () => void;
		onNotOwner?: () => void;
		openScenes?: () => void;
		openLore?: () => void;
	} = $props();

	const scope = untrack(() => ({ actor, world, membersOnly }));

	const privatePanel = $derived(membersOnly && !initialSheet);

	const sameScope = $derived(
		scope.actor === actor && scope.world === world && scope.membersOnly === membersOnly
	);

	let controller = new AbortController();
	let paused = $state<'tab' | 'panel'>();

	const desktop = new MediaQuery('(min-width: 900px)');
	const overview = { label: 'Needs you', icon: 'dashboard', key: 'overview' } as const;
	const gm = { label: 'GM desk', icon: 'dashboard_customize', key: 'desk' } as const;
	const review = { label: 'Applications', icon: 'how_to_reg', key: 'applications' } as const;
	const members = { label: 'Members and invitations', icon: 'groups', key: 'members' } as const;

	const sheet = { label: 'Character sheet', icon: 'badge', key: 'sheet' } as const;
	const about = { label: 'About and rules', icon: 'gavel', key: 'about' } as const;
	const theme = { label: 'Theme', icon: 'palette', key: 'theme' } as const;
	const archive = { label: 'Archive World', icon: 'archive', key: 'archive' } as const;
	const reopen = { label: 'Reopen World', icon: 'play_arrow', key: 'archive' } as const;
	const convert = { label: 'Make members-only', icon: 'lock', key: 'convert' } as const;
	const removal = { label: 'Delete World', icon: 'delete', key: 'delete' } as const;

	const sections = [
		overview,
		gm,
		review,
		{ label: 'Recruiting', icon: 'person_add', key: 'recruiting' },
		sheet,
		members,
		{ label: 'Locations', icon: 'location_on', key: 'locations' },
		{ label: 'Story arcs', icon: 'auto_stories', key: 'arcs' },
		{ label: 'Announcement', icon: 'campaign', key: 'announcement' },
		about,
		theme
	] as const;

	type Section =
		(typeof sections)[number] | typeof archive | typeof reopen | typeof convert | typeof removal;

	let desk = $state<GmDesk>();

	// Private panels unmount on pause. Preserve only the exact pending requests, not the roster.
	let appointment = $state.raw<roles.GmRolesInput>();
	let decision = $state.raw<character.CharacterReviewInput>();
	let sanction = $state.raw<moderation.WorldModerationInput>();
	let applications = $state<{ canLeave: () => boolean }>();
	let selected = $state<Section>();
	let heading = $state<HTMLElement>();
	let nav = $state<HTMLElement>();
	let settings = $state.raw<defs.Settings>();
	let details = $state<defs.Details>();
	let original = $state('');
	let retry = $state.raw<api.ManageWorldInput>();
	let busy = $state(false);
	let issue = $state('');
	let notice = $state('');
	let renew = $state(false);
	let conflict = $state(false);
	let stale = $state(false);
	const isPublic = $derived(settings?.public && !settings.membersOnly);
	const archived = $derived(settings?.details.config?.archived === true);

	// A private profile cannot signal an archive to readers of legacy public scenes.
	const canArchive = $derived(settings?.public !== settings?.membersOnly);
	const changingArchive = $derived(!!retry && retry.action !== 'save');

	const visible = $derived.by(() => {
		const items: Section[] = isPublic ? [...sections] : [about];

		if (settings?.membersOnly) items.push(gm, sheet, theme);

		if (conversionEnabled && isPublic === true && !archived) items.push(convert);

		if (canArchive) items.push(archived ? reopen : archive);
		items.push(removal);

		return items;
	});

	const section = $derived(
		initialSheet
			? sheet
			: (visible.find((item) => item.key === selected?.key) ?? (isPublic ? overview : about))
	);

	const dirty = $derived(!!details && JSON.stringify(details) !== original);
	const locked = $derived(busy || conflict || !!retry || renew);
	let deletion = $state<DeleteWorld>();
	let conversion = $state<ConvertWorld>();
	const changingVisibility = $derived(!!conversion?.isBusy());
	let editor = $state<ThemeEditor>();
	let creatorDirty = $state(false);
	let creatorDraft = $state.raw<defs.Theme>();
	let incomplete = $state(false);
	const unsaved = $derived(dirty || creatorDirty || !!retry);

	const confirmLeave = guardProse(
		() => unsaved || (!desk && (!!appointment || !!decision || !!sanction))
	);

	export function publicArchive(): boolean | undefined {
		return isPublic ? archived : undefined;
	}

	export function canLeave(): boolean {
		return !isBusy() && confirmLeave() && (desk?.canLeave() ?? true);
	}

	export function isBusy(): boolean {
		return busy || changingVisibility || !!deletion?.isBusy() || !!desk?.isBusy();
	}

	async function show(item?: Section) {
		if (changingVisibility) return;

		if (applications && item?.key !== 'applications' && !applications.canLeave()) return;

		if (desk && item?.key !== 'desk') {
			if (!desk.canLeave()) return;
			discardDeskChanges();
		}

		selected = item;
		await tick();
		(item ? heading : nav)?.focus();
	}

	function discardDeskChanges() {
		appointment = undefined;
		decision = undefined;
		sanction = undefined;
	}

	function clear() {
		settings = undefined;
		discardDeskChanges();
		details = undefined;
		retry = undefined;
		original = '';
		notice = '';
		selected = undefined;
		creatorDirty = false;
		creatorDraft = undefined;
		incomplete = false;
		paused = undefined;
	}

	function reset(result: defs.Settings) {
		settings = result;
		details = structuredClone({ ...result.details, config: result.details.config ?? {} });
		original = JSON.stringify(details);
		conflict = false;

		// A tab return may be the first time the owner sees the warning.
		if (!paused) incomplete = false;
		paused = undefined;
		retry = undefined;
	}

	function refresh() {
		if (!confirmLeave()) return;
		void send({ world, actor, action: 'get' });
	}

	function changeArchive() {
		if (!settings || !canArchive || locked || dirty || creatorDirty) return;
		void send({
			world,
			actor,
			action: archived ? 'reopen' : 'archive',
			revision: settings.revision,
			op: crypto.randomUUID()
		});
	}

	function save(event: SubmitEvent) {
		event.preventDefault();

		if (!settings || !details || locked || archived || !dirty) return;
		issue = aboutIssue(details) || recruitingIssue(details);

		if (issue) return;

		// A theme change must not rewrite untouched table or application settings.
		const unchanged = {
			...details,
			config: { ...details.config, theme: settings.details.config?.theme }
		};

		let draft = details;

		if (JSON.stringify(unchanged) !== original) {
			const edited = buildDetails(details);
			edited.config.recruiting = buildRecruiting(details);
			edited.config.sheetFields = trimFields(edited.config.sheetFields);

			if (isPublic) edited.config = { ...edited.config, ...buildPlaces(edited.config) };
			draft = edited;
		}

		if (draft.config) {
			issue = sheetIssue(draft.config) || (isPublic ? placesIssue(draft.config) : '');

			if (issue) return;
		}

		void send({
			world,
			actor,
			action: 'save',
			revision: settings.revision,
			op: crypto.randomUUID(),
			details: $state.snapshot(draft)
		});
	}

	async function request(input: api.ManageWorldInput) {
		const result = await procedure<api.ManageWorldInput, api.ManageWorldOutput>(
			api.ManageWorldNsid,
			membersOnly ? { ...input, membersOnly: true } : input,
			controller.signal,
			actor
		);

		if (
			result.world !== world ||
			result.membersOnly !== membersOnly ||
			(membersOnly && (result.public !== false || result.details?.joinPolicy !== 'invite')) ||
			(settings && result.public !== settings.public)
		)
			return;

		if (
			!result.revision ||
			!result.details ||
			(result.details.config?.archived !== undefined && result.details.config.archived !== true)
		)
			throw new Error('Unconfirmed settings');

		return result;
	}

	async function send(input: api.ManageWorldInput) {
		const { signal } = controller;

		if (
			signal.aborted ||
			busy ||
			changingVisibility ||
			!sameScope ||
			(!isPublic && document.hidden)
		)
			return;

		if (paused === 'panel' || (paused && input.action !== 'get')) return;
		const lifecycle = input.action === 'archive' || input.action === 'reopen';
		const recheck = lifecycle || (input.action === 'save' && !!retry);

		// A tab switch may abort a response after the tenor commits the edit.
		if (lifecycle || input.action === 'save') retry = input;
		busy = true;
		renew = false;
		issue = '';
		notice = '';

		try {
			const result = await request(input);

			if (signal.aborted) return;

			// Another tab can undo an archive before we see its receipt.
			const current = result && recheck ? await request({ world, actor, action: 'get' }) : result;

			if (signal.aborted) return;

			if (!result || !current) {
				clear();
				issue = 'Could not verify this World. Check your access again.';
				onDenied?.();

				return;
			}

			if (paused && unsaved) {
				paused = undefined;

				// A fresh grant permits reading the draft, not rebasing it or replaying a write.
				if (retry) issue = 'We couldn’t confirm the change. Retry the same request.';
				else if (conflict || current.revision !== settings?.revision) showConflict();

				return;
			}

			reset(current);

			if (
				current.revision !== result.revision ||
				(lifecycle && archived !== (input.action === 'archive'))
			)
				issue = 'The World changed again. Showing the latest settings.';
			else if (lifecycle) notice = archived ? 'World archived.' : 'World reopened.';
			else if (input.action === 'save')
				notice = isPublic
					? 'World saved. Public pages may take a moment to update.'
					: 'World saved.';
		} catch (error) {
			if (signal.aborted) return;
			const code = error instanceof XrpcError ? error.error : '';

			if (
				privatePanel &&
				error instanceof XrpcError &&
				(error.status === 401 || code === 'AuthRequired')
			) {
				window.dispatchEvent(new Event('motet:stale-account'));

				return;
			}

			if (code === 'OAuthSessionRequired') {
				if (!isPublic || !dirty) clear();
				renew = true;
			} else if (error instanceof XrpcError && [401, 403, 404].includes(error.status)) {
				if (
					code === 'Forbidden' &&
					input.action === 'get' &&
					!settings &&
					!membersOnly &&
					onNotOwner
				) {
					onNotOwner();

					return;
				}

				clear();
				issue =
					code === 'AuthRequired'
						? 'Reload to check the signed-in account.'
						: 'Only the owner can manage this World. Check your account and membership.';
				onDenied?.();
			} else if (paused) {
				issue = 'Couldn’t check owner access. Try again.';
			} else if (code === 'Conflict' || (lifecycle && code === 'InvalidRequest')) {
				showConflict();
			} else if (code === 'InvalidRequest') {
				retry = undefined;
				issue = 'Check the settings and field limits before trying again.';
			} else if (lifecycle) {
				issue = 'We couldn’t confirm the World’s status. Retry the same request.';
			} else if (input.action === 'save') {
				issue = 'We couldn’t confirm the save. Retry the same changes or reload the World.';
			} else issue = 'We couldn’t load World settings. Try again later.';

			return;
		} finally {
			if (!signal.aborted) busy = false;
		}

		// The member view must reload its own details, not the owner's copy.
		if (input.action !== 'get') onSaved?.();
	}

	function deskDenied(status: number) {
		if (status === 401) {
			window.dispatchEvent(new Event('motet:stale-account'));

			return;
		}

		clear();
		issue = 'Couldn’t confirm GM access. Check your account and membership.';
		onDenied?.();
	}

	function showConflict() {
		conflict = true;
		retry = undefined;
		issue =
			dirty || creatorDirty
				? 'World settings changed. Copy your edits before reloading the latest settings.'
				: 'Reload the latest settings before trying again.';
	}

	// Only the parent can confirm that the same account has returned to this World.
	export function pause() {
		conceal('panel');
	}

	function conceal(reason: 'tab' | 'panel') {
		if (stale || (paused === reason && !busy)) return;
		controller.abort();
		controller = new AbortController();
		busy = false;
		paused = reason;
		issue = '';
		notice = '';

		try {
			const saved = editor?.pause();

			if (saved) {
				creatorDraft = saved.draft;
				incomplete = saved.incomplete;
			}
		} catch {
			// A broken frame must not prevent us from removing the form.
			incomplete = true;
		}

		creatorDirty = !!creatorDraft;
	}

	export function resume() {
		if (!paused || document.hidden) return;
		paused = 'tab';
		void send({ world, actor, action: 'get' });
	}

	function disable() {
		controller.abort();
		stale = true;
		busy = false;
		renew = false;
		issue = 'Reload to check the signed-in account.';
		clear();
	}

	function lock(event: Event) {
		flushSync(privatePanel && event.type === 'motet:stale-account' ? pause : disable);
	}

	$effect(() => {
		if (!sameScope) disable();
	});

	onMount(() => {
		const events = new AbortController();
		const { signal } = events;
		window.addEventListener('motet:stale-account', lock, { signal });
		window.addEventListener('motet:leaving-account', lock, { signal });

		if (document.hidden) conceal('tab');
		else refresh();

		return () => events.abort();
	});

	onDestroy(() => controller.abort());
</script>

<svelte:document
	onvisibilitychange={() => {
		if (stale || renew || paused === 'panel') return;
		if (conversion || (isPublic && section.key !== 'overview' && section.key !== 'desk')) return;
		if (document.hidden) flushSync(() => conceal('tab'));
		else resume();
	}}
/>
<svelte:window
	onpagehide={lock}
	onpageshow={(event) => {
		if (event.persisted) location.reload();
	}}
/>

<div class="manager" aria-busy={busy}>
	{#if sameScope && !paused && settings && details}
		{#if incomplete}<p role="alert">
				Some unfinished Theme Creator edits could not be restored. Check the theme before saving.
			</p>{/if}
		<div class="m-drill" data-pane={selected || initialSheet ? 'content' : 'nav'}>
			{#if !initialSheet}<nav
					class="m-page__panel m-drill__nav"
					aria-label="Manage"
					bind:this={nav}
					tabindex="-1"
				>
					{#each visible as item (item.key)}
						<button
							class="m-page__navItem"
							type="button"
							disabled={changingArchive || changingVisibility}
							aria-current={section.key === item.key ? 'page' : undefined}
							onclick={() => show(item)}
						>
							<span class="m-icon" aria-hidden="true">{item.icon}</span>{item.label}
							<span class="m-icon m-icon--sm next" aria-hidden="true">chevron_right</span>
						</button>
					{/each}
					{#if archived}<p class="m-field__help">Archived · Settings are read-only</p>{/if}
					{#if dirty}<p class="m-field__help">Unsaved World settings</p>{/if}
				</nav>{/if}
			<section
				class="m-drill__content"
				aria-label={section.label}
				bind:this={heading}
				tabindex="-1"
			>
				{#if !initialSheet}<button
						class="m-button m-button--variant_text m-button--size_sm m-drill__back"
						type="button"
						disabled={changingArchive || changingVisibility}
						onclick={() => show()}
						><span class="m-icon" aria-hidden="true">arrow_back</span>Manage</button
					>{/if}
				{#if section.key !== 'applications'}<h2>
						{section.key === 'recruiting' ? 'Recruiting and the join form' : section.label}
					</h2>{/if}
				{#if section.key === 'archive'}
					{#key settings}
						<ArchiveWorld
							{settings}
							{locked}
							dirty={dirty || creatorDirty}
							change={changeArchive}
						/>
					{/key}
				{:else if section.key === 'convert'}
					{#if unsaved || locked}
						<p>Save or discard your changes before making this World members-only.</p>
					{:else}
						{#key settings}
							<ConvertWorld
								bind:this={conversion}
								{actor}
								{world}
								current={{ name: settings.details.displayName, revision: settings.revision }}
							/>
						{/key}
					{/if}
				{:else if section.key === 'delete'}
					<DeleteWorld
						bind:this={deletion}
						{world}
						{actor}
						name={settings.details.displayName}
						disabled={busy}
						ondeleted={() => {
							flushSync(clear);
							location.assign(resolve('/'));
						}}
					/>
				{:else if section.key === 'about' && archived}
					<strong dir="auto">{settings.details.displayName}</strong>
					<WorldAbout
						world={{
							did: world,
							description: settings.details.description,
							config: settings.details.config
						}}
					/>
				{:else if section.key === 'overview' && isPublic}
					{#if selected || desktop.current}
						<NeedsYou
							{world}
							{actor}
							{archived}
							review={() => show(review)}
							invite={() => show(members)}
							desk={() => show(gm)}
						/>
					{/if}
				{:else if section.key === 'desk'}
					<GmDesk
						bind:this={desk}
						bind:pending={appointment}
						bind:reviewPending={decision}
						bind:moderationPending={sanction}
						{world}
						{actor}
						{membersOnly}
						owner
						{openScenes}
						{openLore}
						applications={() => show(review)}
						invitations={() => show(members)}
						onDenied={deskDenied}
					/>
				{:else if section.key === 'members' && isPublic}
					{@const seats = settings.details.config?.recruiting?.seats}
					{#if seats !== undefined}<p class="m-field__help">
							Player limit: {seats}. Pending invitations count towards this limit.
						</p>{/if}
					<Membership
						{actor}
						{world}
						{archived}
						privatePortal={membersOnly}
						privatePlay={membersOnly || conversionEnabled}
					/>
				{:else if section.key === 'applications' && isPublic}
					<Applications {actor} {world} {archived} bind:this={applications} />
				{:else}
					<p class="m-field__help">
						{#if initialSheet}
							{archived
								? 'Archived · Settings are read-only'
								: 'Only World members can see these fields.'}
						{:else if isPublic}Saved settings are permanently public.
						{:else if membersOnly}
							Invitation only. All current members can see the World details, rules, table settings,
							theme and character sheet fields.
						{:else}
							Invitation only. The name and description are shared with readers of World details.
							Other settings are visible in the GM Space.
						{/if}
					</p>
					<form
						class:about={section.key === 'about'}
						method="post"
						onsubmit={save}
						novalidate
						autocomplete="off"
						spellcheck={membersOnly ? false : undefined}
					>
						<fieldset disabled={locked || archived}>
							{#key settings}
								{#if section.key === 'theme' && (isPublic || membersOnly) && details.config}
									<ThemeEditor
										bind:this={editor}
										bind:creatorDraft
										actor={isPublic ? actor : undefined}
										history={isPublic ? { world, actor, revision: settings.revision } : undefined}
										bind:creatorDirty
										bind:theme={details.config.theme}
										name={details.displayName}
										description={details.description}
									/>
								{:else if section.key === 'recruiting' && isPublic}
									<Recruiting bind:details />
								{:else if section.key === 'sheet' && details.config}
									<CharacterSheet bind:config={details.config} isPublic={!!isPublic} />
								{:else if section.key === 'announcement' && isPublic && details.config}
									<PlacesAnnouncement bind:announcement={details.config.announcement} />
								{:else if (section.key === 'locations' || section.key === 'arcs') && isPublic && details.config}
									<Places
										kind={section.key}
										bind:config={details.config}
										saved={settings.details.config}
									/>
								{:else}
									<About bind:details />
								{/if}
							{/key}
						</fieldset>
						<div class="actions">
							<button
								class="m-button m-button--variant_filled"
								type="submit"
								disabled={locked || archived || !dirty}>Save changes</button
							>
							{#if dirty && !locked && !archived}
								<button class="m-button m-button--variant_text" type="button" onclick={refresh}
									>Discard and reload</button
								>
							{/if}
						</div>
					</form>
				{/if}
			</section>
		</div>
	{/if}
	{#if busy}<p role="status">
			{settings && !paused ? 'Updating World settings…' : 'Checking owner access…'}
		</p>{/if}
	{#if notice && !dirty}<p role="status">{notice}</p>{/if}
	{#if issue}<p role="alert">{issue}</p>{/if}
	{#if stale || !sameScope}
		<div>
			<button
				class="m-button m-button--variant_outline"
				type="button"
				onclick={() => location.reload()}>Reload</button
			>
		</div>
	{:else if paused}
		{#if paused === 'tab' && !busy && issue}
			<div>
				<button class="m-button m-button--variant_outline" type="button" onclick={resume}
					>Check owner access</button
				>
			</div>
		{/if}
	{:else if renew}
		<p>Update permissions with your account provider to manage this World.</p>
		<RenewSession {actor} />
	{:else if !busy && (retry || conflict || !settings)}
		<div class="actions">
			{#if retry}
				{@const input = retry}
				<button class="m-button m-button--variant_filled" type="button" onclick={() => send(input)}
					>Retry {input.action}</button
				>
			{/if}
			{#if !changingArchive}
				<button
					class="m-button m-button--variant_outline"
					type="button"
					disabled={changingVisibility}
					onclick={refresh}>Reload settings</button
				>
			{/if}
		</div>
		{#if conversionEnabled && !membersOnly && !settings}
			<ConvertWorld bind:this={conversion} {actor} {world} />
		{/if}
	{/if}
</div>

<style>
	.manager,
	form {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 18px;
		width: 100%;
		overflow-wrap: anywhere;
	}
	.about {
		max-width: 680px;
	}
	.m-drill {
		display: flex;
		align-items: flex-start;
		gap: 24px 36px;
	}
	nav {
		flex: 1 1 248px;
		min-width: 0;
	}
	nav p {
		padding: 8px 12px;
	}
	.next {
		margin-inline-start: auto;
	}
	section {
		display: flex;
		flex-direction: column;
		gap: 24px;
		flex: 999 1 560px;
		min-width: 0;
	}
	h2 {
		margin: 0;
		text-transform: var(--display-case);
		letter-spacing: var(--display-tracking);
		font: var(--display-weight) calc(26px * var(--display-adjust, 1))/1.15 var(--font-display);
	}
	fieldset {
		min-width: 0;
	}
	.actions {
		display: flex;
		gap: 8px;
		align-items: center;
		flex-wrap: wrap;
	}
	[role='alert'] {
		color: var(--danger-ink);
	}
	@media (min-width: 900px) {
		nav {
			flex: 0 0 248px;
			position: sticky;
			top: calc(var(--chrome-offset, 72px) + 16px);
		}
		.next {
			display: none;
		}
	}
</style>
