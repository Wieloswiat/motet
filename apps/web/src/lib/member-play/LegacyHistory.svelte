<script lang="ts">
	import { at_motet_pilot_memberhistory as api } from '@motet/lexicons';
	import { flushSync, onMount, tick } from 'svelte';
	import { procedure, XrpcError } from '#lib/api.js';
	import { activeReader, onSafetyChange } from '#lib/inbox/resource.svelte.js';
	import { filters, type Filters } from '#lib/moderation/api.js';
	import { visibility } from '#lib/moderation/reading.js';
	import { byteLength, isString } from '#lib/text.js';
	import { isSceneKey } from '../../routes/w/[world]/play/records.js';
	import { decodeMemberScenePage, type JsonValue, type MemberPlace } from './page.js';
	import { privatePostText } from './prose/format.js';
	import ThreadPost from './thread/ThreadPost.svelte';

	let { actor, world, onDenied }: { actor: string; world: string; onDenied?: () => void } =
		$props();

	type Trail = (string | undefined)[];

	type Selected = { scene: string; directory: Trail };

	type Reply = api.MemberHistoryOutput & { places: JsonValue[] };

	type Page = {
		trail: Trail;
		selected?: Selected;
		next?: string;
		scenes: api.Scene[];
		places: MemberPlace[];
	};

	let page = $state.raw<Page>();
	let pending = $state.raw<AbortController>();
	let issue = $state('');
	let heading = $state<HTMLElement>();
	let browse = $state<HTMLButtonElement>();
	const active = activeReader(() => actor, clear);
	const scope = $derived(active() ? { actor, world } : undefined);

	$effect.pre(() => {
		if (scope) return clear;
	});

	onMount(() => onSafetyChange(conceal));

	function clear() {
		pending?.abort();
		pending = undefined;
		page = undefined;
		issue = '';
	}

	function conceal() {
		flushSync(clear);
	}

	function close() {
		conceal();
		browse?.focus();
	}

	function byline(author: string) {
		return author === actor ? 'You' : `Player …${author.slice(-6)}`;
	}

	function checked(reply: Reply, safety: Filters, trail: Trail, selected?: Selected): Page {
		const { scenes, places, cursor: next } = reply;

		if (
			reply.actor !== actor ||
			reply.world !== world ||
			!Array.isArray(scenes) ||
			scenes.length > 16 ||
			new Set(scenes.map(({ scene }) => scene)).size !== scenes.length ||
			scenes.some((item) => {
				const { scene, title } = item;

				return (
					Object.keys(item).length !== 2 ||
					!isString(scene) ||
					!isSceneKey(scene) ||
					!isString(title) ||
					byteLength(title) > 1200
				);
			}) ||
			!Array.isArray(places) ||
			(next !== undefined &&
				(!isString(next) || !next || byteLength(next) > 512 || trail.includes(next)))
		)
			throw new Error('Unconfirmed history page');

		const visible = scenes.filter(({ title }) => visibility(safety, { text: title }) === 'show');

		if (!selected) {
			if (places.length) throw new Error('Unexpected posts in the directory');

			return { scenes: visible, places: [], next, trail };
		}

		if (scenes.length !== 1 || visible[0]?.scene !== selected.scene)
			throw new Error('Unconfirmed scene');
		const thread = decodeMemberScenePage({ title: visible[0].title, places });

		if (!thread) throw new Error('Unconfirmed history');

		// Check formatted text as well as the raw words the server checked. Never offer a reveal.
		const rows = thread.places.map((entry): MemberPlace => {
			if (entry.kind === 'withheld') return entry;

			if (entry.createdAt || entry.roll || entry.npcName || entry.memberCharacter)
				throw new Error('Unexpected post fields');
			const { author, body, place } = entry;

			const text = safety.words.length
				? `${byline(author)} ${author} ${privatePostText(body)}`
				: '';

			return visibility(safety, { author, text }) === 'show' ? entry : { kind: 'withheld', place };
		});

		return { scenes: visible, places: rows, next, trail, selected };
	}

	// Keep only cursors for Back. Recheck access even to a page the player just read.
	async function read(trail: Trail = [undefined], selected?: Selected) {
		if (!scope || pending || document.hidden) return;
		clear();
		const visit = scope;
		pending = new AbortController();
		const { signal } = pending;
		const current = () => !signal.aborted && !document.hidden && scope === visit;

		try {
			// A loopback or local server can be reachable even when the browser
			// reports offline. Require fresh replies; an offline event aborts both.
			const safety = await filters({ actor, action: 'get' }, signal);

			if (!current()) return;

			if (visibility(safety, { author: world, text: '' }) !== 'show') {
				issue = 'Your safety settings hide this World.';

				return;
			}

			const request = AbortSignal.any([signal, AbortSignal.timeout(20_000)]);

			const reply = await procedure<api.MemberHistoryInput, Reply>(
				api.MemberHistoryNsid,
				{ actor, world, scene: selected?.scene, cursor: trail.at(-1) },
				request,
				actor
			);

			request.throwIfAborted();

			if (current()) page = checked(reply, safety, trail, selected);
		} catch (error) {
			if (!current()) return;
			issue = 'Couldn’t open earlier scenes. Check your connection and member access.';

			if (error instanceof XrpcError) {
				if (error.status === 401 || error.error === 'AuthRequired')
					window.dispatchEvent(new Event('motet:stale-account'));
				else if (error.status === 403 || error.status === 404) onDenied?.();
			}
		} finally {
			if (!signal.aborted) {
				pending = undefined;
				await tick();

				if (current()) (heading ?? browse)?.focus();
			}
		}
	}
</script>

<svelte:window onpagehide={conceal} onoffline={conceal} />

{#if scope}
	<section aria-label="Earlier scenes" translate="no">
		{#if page}
			{@const { scenes, places, selected, next, trail } = page}
			<header>
				<h2 dir="auto" tabindex="-1" bind:this={heading}>
					{selected ? scenes[0].title.trim() || 'Untitled scene' : 'Earlier scenes'}
				</h2>
				{#if selected}
					<button
						class="m-button m-button--variant_text"
						type="button"
						onclick={() => read(selected.directory)}
					>
						<span class="m-icon" aria-hidden="true">arrow_back</span>Back to earlier scenes
					</button>
				{/if}
				<button class="m-button m-button--variant_text" type="button" onclick={close}
					>Hide history</button
				>
			</header>
			<p class="m-field__help">Read only · Published before this World became members only.</p>
			{#if selected}
				<div class="m-world__stream">
					{#each places as entry (`${entry.place.epoch}:${entry.place.seq}`)}
						{#if entry.kind === 'post'}
							<ThreadPost {entry} player={byline(entry.author)} focus={false} unmuted={false} />
						{:else}
							<p class="m-field__help">Post unavailable.</p>
						{/if}
					{:else}
						<p role="status">No posts on this page.</p>
					{/each}
				</div>
			{:else}
				{#each scenes as { scene, title } (scene)}
					<button
						type="button"
						class="m-page__navItem row"
						onclick={() => read(undefined, { scene, directory: trail })}
					>
						<bdi>{title.trim() || 'Untitled scene'}</bdi><span class="m-icon" aria-hidden="true"
							>chevron_right</span
						>
					</button>
				{:else}
					<p role="status">No scenes to show on this page.</p>
				{/each}
			{/if}
			{#if next || trail.at(-1)}
				<nav aria-label="History pages">
					{#if trail.at(-1)}<button
							type="button"
							class="m-button m-button--variant_text"
							onclick={() => read(undefined, selected)}>First page</button
						>{/if}
					{#if trail.length > 1}<button
							type="button"
							class="m-button m-button--variant_outline"
							onclick={() => read(trail.slice(0, -1), selected)}>Previous page</button
						>{/if}
					{#if next}<button
							type="button"
							class="m-button m-button--variant_outline"
							onclick={() => read([...trail.slice(-63), next], selected)}>Next page</button
						>{/if}
				</nav>
			{/if}
		{:else if pending}
			<p role="status">Checking access to earlier scenes…</p>
			<button type="button" class="m-button m-button--variant_text" onclick={close}>Cancel</button>
		{:else}
			{#if issue}<p role="alert">{issue}</p>{/if}
			<button
				type="button"
				class="m-button m-button--variant_outline"
				bind:this={browse}
				onclick={() => read()}
			>
				<span class="m-icon" aria-hidden="true">history</span>Browse earlier scenes
			</button>
			<p class="m-field__help">Read-only scenes from when this World was public.</p>
		{/if}
	</section>
{/if}

<style>
	section {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 8px;
		font: var(--text-ui-body);
		overflow-wrap: anywhere;
	}
	header,
	nav {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 8px;
	}
	h2 {
		min-width: 0;
		margin-inline-end: auto;
		scroll-margin-top: calc(var(--chrome-offset, 72px) + 12px);
	}
	button {
		justify-self: start;
		max-width: 100%;
		height: auto;
		min-height: 44px;
		white-space: normal;
	}
	.row {
		width: 100%;
		justify-content: space-between;
		text-align: start;
		border-bottom: 1px solid var(--line);
	}
</style>
