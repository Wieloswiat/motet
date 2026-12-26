<script lang="ts">
	import { page } from '$app/state';
	import { onMount, untrack } from 'svelte';
	import {
		at_motet_pilot_getlore as lore,
		at_motet_pilot_getpublicprofile as profile,
		at_motet_pilot_getpubliccharacter as character,
		at_motet_pilot_getscene as scene,
		at_motet_pilot_getworld as worlds,
		at_motet_pilot_listworldcharacters as directory,
		at_motet_pilot_search as search,
		type at_motet_pilot_loredefs as defs
	} from '@motet/lexicons';
	import { query as read, XrpcError } from '#lib/api.js';
	import { onSafetyChange } from '#lib/inbox/resource.svelte.js';
	import { clearOnLeave, filters, type Filters } from '#lib/moderation/api.js';
	import { visibility } from '#lib/moderation/reading.js';
	import { validWorldHandle, worldName } from '#lib/motet/world-name.js';
	import { cardMatches } from '../../routes/characters/card.js';
	import { sheetText } from '../../routes/characters/safety.js';
	import { cursorBefore } from '../../routes/w/[world]/play/reading.js';
	import { decodeScene } from '../../routes/w/[world]/play/records.js';
	import { tabs } from '../../routes/search/search.js';
	import {
		choice,
		lorePages,
		matches,
		optionDetail,
		pastedTarget,
		profileChoice,
		selectable,
		worldCards,
		type Choice,
		type Kind
	} from './options.js';
	import type { LinkTarget } from './targets.js';

	let {
		world,
		pages,
		excludePage,
		initial = 'people',
		query = '',
		onpick,
		oncancel
	}: {
		world?: string;
		pages?: defs.Summary[];
		excludePage?: string;
		initial?: Kind;
		query?: string;
		onpick: (target: LinkTarget, label: string) => void;
		oncancel: () => void;
	} = $props();

	const id = $props.id();
	const categories: Kind[] = ['people', 'characters', 'lore', 'scenes'];
	const available = $derived(world ? categories : categories.slice(0, 2));
	const names = { people: 'Players', characters: 'Characters', lore: 'Lore', scenes: 'Scenes' };

	const hints = {
		people: 'Name, @handle or paste a link',
		characters: 'Character name or paste a link',
		lore: 'Page, parent or paste a link',
		scenes: 'Title, location or paste a link'
	};

	const groups = {
		profile: 'people',
		character: 'characters',
		lore: 'lore',
		scene: 'scenes',
		world: 'worlds'
	} as const;

	const limit = 24;
	let field: HTMLInputElement;
	let kind = $derived(available.includes(initial) ? initial : 'people');
	let text = $derived(query);
	let everywhere = $state(false);
	let composing = $state(false);
	let active = $state(-1);
	let busy = $state(false);
	let checking = $state(false);
	let issue = $state('');
	let attempt = $state(0);
	let lifetime: AbortSignal;
	const actor: string | undefined = untrack(() => page.data.session?.did);
	let settings = $state.raw<Filters | null | undefined>(actor ? undefined : null);
	let failed = $state(false);
	let stale = $state(false);

	const closed = $derived(
		stale || page.data.sessionUnavailable || actor !== page.data.session?.did
	);

	const account = clearOnLeave(() => {
		stale = true;
		settings = undefined;
		text = '';
	});

	let safetyCheck: AbortController | undefined;

	let result = $state.raw<{ choices: Choice[]; cursor?: string }>({ choices: [] });
	const term = $derived(text.trim().toLowerCase());

	const pasted = $derived(
		pastedTarget(text, import.meta.env.SSR ? '' : location.origin, world, excludePage)
	);

	const group = $derived(pasted ? groups[pasted.kind] : kind);
	const long = $derived(pasted === undefined && text.length > 640);

	const visible = $derived.by(() => {
		const current = settings;

		return closed || current === undefined
			? []
			: result.choices.filter((item) => selectable(current, item));
	});

	const filtered = $derived(
		kind === 'lore' && !pasted && term
			? visible.filter(({ title, detail }) => `${title} ${detail}`.toLowerCase().includes(term))
			: visible
	);

	// Overridden by page buttons only. A change to the search or safety settings
	// starts from the first page, never a cursor from a different search.
	let criteria = $derived(searchPage());
	let local = $derived({ choices: filtered, start: 0 });
	const options = $derived(local.choices.slice(local.start, local.start + limit));
	const more = $derived(!!result.cursor || local.start + limit < local.choices.length);
	const paged = $derived(!!criteria?.cursor || local.start > 0);
	const paginated = $derived(paged || more);

	function changePage(next: boolean) {
		if (!criteria || busy || checking) return;
		active = -1;
		field.focus();

		if (kind === 'lore') local = { choices: filtered, start: next ? local.start + limit : 0 };
		else criteria = searchPage(next ? result.cursor : undefined);
	}

	// Never inherit another tab's safety choices, or fall back to guest results on failure.
	async function checkSafety() {
		if (!actor || closed) return;
		safetyCheck?.abort();
		safetyCheck = new AbortController();
		const signal = AbortSignal.any([account, safetyCheck.signal]);
		settings = undefined;
		failed = false;

		try {
			const result = await filters({ actor, action: 'get' }, signal);

			if (!signal.aborted && !closed) settings = result;
		} catch {
			if (!signal.aborted) failed = true;
		}
	}

	onMount(() => {
		field.focus();

		if (!actor) return;
		void checkSafety();

		return onSafetyChange(() => {
			if (!failed) void checkSafety();
		});
	});

	function fetcher(lifetime: AbortSignal): typeof fetch {
		const signal = AbortSignal.any([lifetime, AbortSignal.timeout(8000)]);

		return (url, init) =>
			fetch(url, { ...init, signal, mode: 'same-origin', referrerPolicy: 'origin' });
	}

	async function publicProfile(request: typeof fetch, author: string) {
		const { profile: current, handle } = await read<profile.GetPublicProfileOutput>(
			request,
			profile.GetPublicProfileNsid,
			{ author }
		);

		if (current.author !== author || !current.cid || (handle && !validWorldHandle(handle)))
			return [];
		const title = current.displayName || (handle && `@${handle}`);

		return title ? profileChoice(author, title, handle) : [];
	}

	// Resolve the public record, never the pasted URL. Preserve exact destinations even
	// when another revision or card has the same title.
	async function exact(
		request: typeof fetch,
		target: LinkTarget,
		filters: Filters | null
	): Promise<Choice[]> {
		if (target.kind === 'profile') return publicProfile(request, target.author);
		const { world } = target;

		if (target.kind === 'character') {
			const { author, rkey } = target;

			if (world) {
				const { characters } = await read<directory.ListWorldCharactersOutput>(
					request,
					directory.ListWorldCharactersNsid,
					{ world, author, rkey }
				);

				const [entry] = characters;

				return entry?.author === author && cardMatches(entry.card, author, rkey)
					? worldCards(world, [entry], filters)
					: [];
			}

			const card = await read<character.GetPublicCharacterOutput>(
				request,
				character.GetPublicCharacterNsid,
				{ author, rkey }
			);

			if (!cardMatches(card, author, rkey)) return [];

			if (filters?.words.length && visibility(filters, { text: sheetText(card) }) !== 'show')
				return [];

			return choice(target, card.name, author);
		}

		if (target.kind === 'scene') {
			const { place } = target;

			const data = await read<scene.GetSceneOutput>(request, scene.GetSceneNsid, {
				actor: target.world,
				scene: target.scene,
				limit: 1,
				cursor: cursorBefore(place)
			});

			const entry = decodeScene(data.scene, target.world);
			const [post] = data.posts;

			if (
				data.world.did !== target.world ||
				entry?.key !== target.scene ||
				visibility(filters, { author: entry.openedBy, text: '' }) !== 'show' ||
				(place &&
					(post?.place.epoch !== place.epoch ||
						post.place.seq !== place.seq ||
						visibility(filters, { author: post.author, text: '', record: post.value }) !== 'show'))
			)
				return [];

			return choice(target, entry.title, place ? `Post ${place.epoch}:${place.seq}` : target.scene);
		}

		if (target.kind === 'lore' && target.page) {
			const { page, version, anchor } = target;

			const { current } = await read<lore.GetLoreOutput>(request, lore.GetLoreNsid, {
				world,
				page,
				version
			});

			if (current?.page !== page || (version && current.cid !== version)) return [];

			return choice(
				target,
				current.title,
				[version ? 'Pinned revision' : 'Lore', anchor].filter(Boolean).join(' · ')
			);
		}

		const data = await read<worlds.GetWorldOutput>(request, worlds.GetWorldNsid, { actor: world });
		const name = worldName(data);

		if (data.did !== world || !name) return [];

		return target.kind === 'world' ? choice(target, name, 'World') : choice(target, 'Lore', name);
	}

	async function find(
		kind: Kind,
		world: string | undefined,
		q: string,
		signal: AbortSignal,
		filters: Filters | null,
		cursor?: string
	) {
		const request = fetcher(signal);

		if (kind === 'lore') {
			const data = await read<lore.GetLoreOutput>(request, lore.GetLoreNsid, { world });

			return { choices: world ? lorePages(world, data.pages, excludePage) : [] };
		}

		if (kind === 'characters' && world) {
			const data = await read<directory.ListWorldCharactersOutput>(
				request,
				directory.ListWorldCharactersNsid,
				{ world, q, cursor }
			);

			return { choices: worldCards(world, data.characters, filters), cursor: data.cursor };
		}

		const data = await read<search.SearchOutput>(request, search.SearchNsid, {
			kind,
			q,
			world,
			limit,
			cursor,
			archived: true
		});

		return { choices: matches(kind, data.hits, filters, world), cursor: data.cursor };
	}

	function searchPage(cursor?: string) {
		if (composing || closed || settings === undefined || pasted === null || long) return;
		const current = settings;
		const target = pasted;
		const category = kind;

		const scope =
			category === 'people' || (category === 'characters' && everywhere) ? undefined : world;

		// The lore endpoint returns the whole tree. Search its breadcrumbs locally.
		const q = target || category === 'lore' ? '' : text.trim();

		if (!target && category === 'people' && (!q || q === '@')) return;

		return { category, scope, q, current, target, cursor };
	}

	$effect(() => {
		void attempt;
		active = -1;
		busy = false;
		checking = false;
		issue = '';
		result = { choices: [] };

		if (!criteria) return;
		const { category, scope, q, current, target, cursor } = criteria;

		if (!target && category === 'lore' && pages && scope) {
			result = { choices: lorePages(scope, pages, excludePage) };

			return;
		}

		busy = true;
		const controller = new AbortController();
		const signal = AbortSignal.any([controller.signal, account]);
		lifetime = signal;

		const timer = setTimeout(
			async () => {
				try {
					const data = target
						? { choices: await exact(fetcher(signal), target, current) }
						: await find(category, scope, q, signal, current, cursor);

					if (!signal.aborted) result = data;
				} catch (error) {
					if (
						target &&
						error instanceof XrpcError &&
						(error.status === 400 || error.status === 404)
					)
						return;

					if (!signal.aborted)
						issue =
							error instanceof XrpcError && error.status === 400
								? 'Try a shorter search.'
								: 'Couldn’t load public results.';
				} finally {
					if (!signal.aborted) busy = false;
				}
			},
			q && !cursor ? 220 : 0
		);

		return () => {
			clearTimeout(timer);
			controller.abort();
		};
	});

	async function pick(item: Choice) {
		const current = settings;

		if (current === undefined || checking || composing || !options.includes(item)) return;
		const { target, label } = item;

		// Validate only the chosen profile. Search can outlive a handle change or deletion.
		if (target.kind === 'profile') {
			const signal = lifetime;
			checking = true;

			try {
				const [fresh] = await publicProfile(fetcher(signal), target.author);

				if (signal.aborted || current !== settings || !options.includes(item)) return;

				// A display name can spell the old @handle even after the player loses it.
				if (
					!fresh ||
					fresh.profileHandle !== item.profileHandle ||
					fresh.label !== label ||
					!selectable(current, fresh)
				) {
					result = { choices: [] };
					issue = 'This profile changed. Search again.';

					return;
				}
			} catch {
				if (!signal.aborted) issue = 'This public profile isn’t available.';

				return;
			} finally {
				if (!signal.aborted) checking = false;
			}
		}

		onpick(target, label);
	}

	function escape(event: KeyboardEvent) {
		if (event.key === 'Escape' && !event.isComposing && !composing) {
			event.preventDefault();
			event.stopPropagation();
			oncancel();
		}
	}

	function navigate(event: KeyboardEvent) {
		if (event.isComposing || composing) return;

		if (event.key === 'Escape') escape(event);
		else if (event.key === 'Enter') {
			event.preventDefault();
			event.stopPropagation();

			if (options[active]) void pick(options[active]);
			else if (options.length === 1 && !paginated) void pick(options[0]);
		} else if (options.length && (event.key === 'ArrowDown' || event.key === 'ArrowUp')) {
			event.preventDefault();
			active =
				event.key === 'ArrowDown'
					? (active + 1) % options.length
					: (active <= 0 ? options.length : active) - 1;
			document.getElementById(`${id}-${active}`)?.scrollIntoView({ block: 'nearest' });
		}
	}
</script>

<div class="picker" role="group" aria-label="Insert a public link">
	<div class="m-tabs__root" role="group" aria-label="Link type">
		{#each available as category (category)}
			<button
				class="m-tabs__tab"
				type="button"
				disabled={closed}
				aria-pressed={group === category}
				onkeydown={escape}
				onclick={() => {
					if (pasted) text = '';
					kind = category;
					field.focus();
				}}>{names[category]}</button
			>
		{/each}
	</div>
	{#if !closed && !pasted && kind === 'characters' && world}
		<label class="m-checkbox__root"
			><input
				class="m-checkbox__control"
				type="checkbox"
				onkeydown={(event) => {
					if (event.key === 'Enter') event.preventDefault();
					else escape(event);
				}}
				bind:checked={everywhere}
			/><span class="m-checkbox__label">Include characters outside this World</span></label
		>
	{/if}
	<div class="tools">
		<div class="m-input__root">
			<span class="m-input__addon" data-side="start" aria-hidden="true"
				><span class="m-icon">search</span></span
			>
			<input
				bind:this={field}
				type="search"
				role="combobox"
				class="m-input__control"
				aria-label="Search {names[kind].toLowerCase()}"
				placeholder={hints[kind]}
				autocomplete="off"
				spellcheck="false"
				maxlength="16385"
				disabled={closed}
				aria-autocomplete="list"
				aria-expanded={options.length > 0}
				aria-controls={options.length ? `${id}-choices` : undefined}
				aria-activedescendant={options[active] ? `${id}-${active}` : undefined}
				value={closed ? '' : text}
				oninput={(event) => {
					active = -1;
					text = event.currentTarget.value;
				}}
				onkeydown={navigate}
				oncompositionstart={() => (composing = true)}
				oncompositionend={() => (composing = false)}
			/>
		</div>
		<button
			class="m-button m-button--variant_text m-button--size_sm"
			type="button"
			onkeydown={escape}
			onclick={oncancel}>Cancel</button
		>
	</div>
	{#if closed}
		<div class="m-field__help" role="alert">Reload to check your account.</div>
	{:else if failed || issue}
		<div class="m-field__help" role="alert">
			{failed ? 'Couldn’t load your safety settings.' : issue}<button
				type="button"
				class="m-button m-button--variant_text m-button--size_sm"
				onkeydown={escape}
				onclick={() => {
					if (failed) void checkSafety();
					else attempt++;
					field.focus();
				}}>Retry</button
			>
		</div>
	{/if}
	{#if !closed && !failed && !composing}
		<div class="m-field__help" role="status">
			{#if settings === undefined}Checking safety settings…
			{:else if pasted === null}Use a public Motet link for this editor.
			{:else if long}Try a shorter search.
			{:else if busy}Searching…{:else if checking}Checking profile…
			{:else if !options.length && !issue}
				{#if pasted}No public match for this link.
				{:else if paginated}No visible matches on this page.
				{:else if kind === 'people' && (!term || term === '@')}Search published Motet profiles only.
				{:else if kind === 'people'}No matching published Motet profiles.
				{:else if kind === 'characters' && world && !everywhere}No matching characters in this
					World.
				{:else}No public matches.{/if}
			{:else if options.length}<span class="m-visually-hidden">{options.length} results</span>{/if}
		</div>
	{/if}
	{#if options.length}
		<div
			class="m-listbox__root"
			role="listbox"
			aria-label={pasted ? tabs[group].label : names[kind]}
			id="{id}-choices"
		>
			{#each options as item, i (item)}
				<button
					id="{id}-{i}"
					type="button"
					role="option"
					onkeydown={escape}
					tabindex="-1"
					class="m-listbox__option"
					aria-selected={i === active}
					data-active={i === active || undefined}
					onmousedown={(e) => e.preventDefault()}
					onclick={() => pick(item)}
				>
					<span class="m-icon" aria-hidden="true">{tabs[group].icon}</span>
					<span class="m-listbox__optionText"
						><bdi class="m-listbox__optionLabel">{item.title}</bdi>{#if item.detail}<bdi
								class="m-listbox__optionDescription">{optionDetail(item, options, paginated)}</bdi
							>{/if}</span
					>
				</button>
			{/each}
		</div>
	{/if}
	{#if criteria && !busy && paginated}
		<div class="tools" role="group" aria-label="Result pages">
			{#if paged}
				<button
					class="m-button m-button--variant_text m-button--size_sm"
					type="button"
					disabled={checking}
					onkeydown={escape}
					onclick={() => changePage(false)}>First page</button
				>
			{/if}
			{#if more}
				<button
					class="m-button m-button--variant_outline m-button--size_sm"
					type="button"
					disabled={checking}
					onkeydown={escape}
					onclick={() => changePage(true)}>Next page</button
				>
			{/if}
		</div>
	{/if}
</div>

<style>
	.picker {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: var(--space-2);
		min-width: 0;
		padding: var(--space-3);
		border: 1px solid var(--line);
		border-radius: var(--radius-md);
		background: var(--surface-quiet);
		overflow-wrap: anywhere;
	}
	.m-tabs__tab {
		padding-inline: var(--space-2);
		cursor: pointer;
	}
	.m-tabs__tab[aria-pressed='true'] {
		color: var(--ink);
	}
	.m-tabs__tab[aria-pressed='true']::after {
		scale: 1 1;
	}
	.tools {
		display: flex;
		gap: var(--space-1);
		align-items: center;
	}
	input[type='search'] {
		font-size: 16px;
	}
	.m-field__help {
		align-items: center;
	}
	.m-listbox__root {
		min-width: 0;
		max-height: min(230px, 40vh);
		box-shadow: none;
	}
	.m-listbox__option {
		width: 100%;
		text-align: start;
	}
	.m-listbox__option:hover {
		background-color: var(--surface-quiet);
	}
	.m-listbox__optionLabel {
		white-space: normal;
	}
</style>
