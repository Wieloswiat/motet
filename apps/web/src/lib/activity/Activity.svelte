<script lang="ts">
	import { resolve } from '$app/paths';
	import { flushSync, onMount, tick } from 'svelte';
	import { XrpcError } from '#lib/api.js';
	import { subscribeAccounts } from '#lib/components/accounts.js';
	import RenewSession from '#lib/components/RenewSession.svelte';
	import { onAccountLeave } from '#lib/inbox/resource.svelte.js';
	import { readerFilters, visibility } from '#lib/moderation/reading.js';
	import { localPreferences } from '#lib/motet/local-preferences.svelte.js';
	import { listActivity } from './client.js';

	let {
		actor,
		surface,
		needs = false
	}: { actor: string; surface: 'home' | 'inbox'; needs?: boolean } = $props();

	const prefs = localPreferences();
	const filters = readerFilters();
	const home = $derived(surface === 'home');
	let active = $state(false);

	const reader = $derived.by(() => {
		const settings = filters();

		if (active && settings) return { actor, settings, needs };
	});

	let page = $state.raw<Awaited<ReturnType<typeof listActivity>>>();
	let cursor = $state<string>();
	let phase = $state<'initial' | 'loading' | 'ready' | 'renew' | 'failed'>('initial');
	let pending: AbortController | undefined;
	let heading = $state<HTMLHeadingElement>();

	// Only AccountGuard can reopen a hidden tab. Its periodic checks must not restart paging.
	onMount(() => {
		active = !document.hidden;
		const leave = onAccountLeave(() => (active = false));

		const unsubscribe = subscribeAccounts(([current]) => {
			active = !document.hidden && current?.did === actor;
		});

		return () => {
			unsubscribe();
			leave();
		};
	});

	$effect(() => {
		if (!reader) return;
		void load();

		return () => {
			pending?.abort();
			pending = undefined;
			cursor = undefined;
			page = undefined;
			phase = 'initial';
		};
	});

	async function load(next?: string, focus = false) {
		const current = reader;

		if (!current || pending) return;
		pending = new AbortController();
		const { signal } = pending;
		cursor = next;
		page = undefined;
		phase = focus ? 'loading' : 'initial';

		try {
			// The tenor pages over Worlds, not matches. Skip sparse pages without scanning the host.
			let after = next;

			for (let remaining = 3; remaining > 0; remaining--) {
				const result = await listActivity(current.actor, signal, after);

				if (signal.aborted || current !== reader) return;

				const items = result.items.filter((item) => {
					if (current.needs && !item.needs) return false;
					const text = item.title ? `${item.name} ${item.title}` : item.name;

					return visibility(current.settings, { author: item.world, text }) === 'show';
				});

				after = result.cursor;

				if (!items.length && after && remaining > 1) continue;

				page = { items, cursor: after };
				phase = 'ready';
				break;
			}
		} catch (error) {
			if (signal.aborted || current !== reader) return;

			if (error instanceof XrpcError && error.status === 401) {
				window.dispatchEvent(new Event('motet:stale-account'));

				return;
			}

			phase =
				error instanceof XrpcError && error.error === 'OAuthSessionRequired' ? 'renew' : 'failed';
		} finally {
			if (!signal.aborted) pending = undefined;
		}

		if (focus) {
			await tick();

			if (!signal.aborted && reader === current) heading?.focus();
		}
	}

	const empty = $derived(phase === 'ready' && !page?.items.length && !cursor && !page?.cursor);
</script>

<svelte:document
	onvisibilitychange={() => {
		if (document.hidden) flushSync(() => (active = false));
	}}
/>

{#if reader && phase !== 'initial' && !empty}
	<section class:home class:m-page__panel={home} aria-labelledby="activity-heading">
		<h2 id="activity-heading" tabindex="-1" bind:this={heading}>Player activity</h2>
		{#if phase === 'loading'}
			<p role="status">Checking activity…</p>
		{:else if phase === 'renew'}
			<details>
				<summary>Show turns, invitations and applications</summary>
				<RenewSession {actor} />
			</details>
		{:else if phase === 'failed'}
			<div class="actions">
				<span role="status">Couldn’t load player activity.</span>
				<button
					class="m-button m-button--variant_text m-button--size_sm"
					type="button"
					onclick={() => load(cursor, true)}>Retry activity</button
				>
			</div>
		{:else if page?.items.length}
			<div class="entries">
				{#each page.items as item (item)}
					{@const world = encodeURIComponent(item.world)}
					{@const date = item.dueAt ?? item.updatedAt}
					<a
						class="m-inbox-item__root"
						data-sveltekit-preload-data="false"
						href={item.scene
							? resolve('/w/[world]/play/[scene]', { world, scene: encodeURIComponent(item.scene) })
							: item.kind === 'invited'
								? resolve('/w/[world]/members', { world })
								: resolve('/w/[world]/apply', { world })}
					>
						<span class="m-avatar m-avatar--kind_world m-avatar--size_sm" aria-hidden="true"
							>{item.name.match(/^./u)?.[0].toUpperCase()}</span
						>
						<span class="m-inbox-item__main">
							<span class="m-inbox-item__kind" class:actionable={item.needs}>
								<span class="m-icon" aria-hidden="true">{item.icon}</span>{item.label}
								{#if item.title}<bdi class="m-inbox-item__in">{item.name}</bdi>{/if}
							</span>
							<bdi class="m-inbox-item__title">{item.title ?? item.name}</bdi>
						</span>
						{#if date}
							<time class="m-inbox-item__side" datetime={date}
								>{item.dueAt ? 'Due ' : ''}{prefs.dateLabel(date)}</time
							>
						{/if}
					</a>
				{/each}
			</div>
		{:else}
			<p role="status">No activity on this page.</p>
		{/if}
		{#if phase === 'ready' && (cursor || page?.cursor)}
			<div class="actions">
				{#if cursor}
					<button
						class="m-button m-button--variant_text m-button--size_sm"
						type="button"
						onclick={() => load(undefined, true)}>First page</button
					>
				{/if}
				{#if page?.cursor}
					<button
						class="m-button m-button--variant_text m-button--size_sm"
						type="button"
						onclick={() => load(page?.cursor, true)}
						>More activity<span class="m-icon" aria-hidden="true">arrow_forward</span></button
					>
				{/if}
			</div>
		{/if}
	</section>
{/if}

<style>
	section {
		min-width: 0;
		container-type: inline-size;
		color: var(--ink-muted);
		font: 400 0.875rem/1.45 var(--font-ui);
	}
	h2 {
		margin: 0 0 0.25rem;
		padding-inline: 0.875rem;
		font: 600 0.8125rem/1.4 var(--font-ui);
		scroll-margin-top: calc(var(--chrome-offset) + 2rem);
	}
	.home {
		flex: 1 1 19rem;
		padding: 1rem 1rem 0.625rem;
		gap: 0.5rem;
	}
	.home h2 {
		font-size: 0.9375rem;
		color: var(--ink);
		padding: 0;
	}
	.home .entries {
		display: grid;
		grid-template-columns: repeat(auto-fit, minmax(min(20rem, 100%), 1fr));
		column-gap: 1rem;
		margin-inline: -0.5rem;
	}
	a {
		grid-template-columns: auto minmax(0, 1fr);
		column-gap: 0.625rem;
		padding-inline: 0.5rem;
		align-items: center;
		overflow-wrap: anywhere;
	}
	.home a {
		padding: 0.5rem;
		box-shadow: none;
		border-radius: var(--radius-md);
	}
	.home .m-inbox-item__title {
		order: -1;
		font-weight: 600;
	}
	.m-inbox-item__title {
		font-size: 0.9375rem;
		line-height: 1.4;
	}
	.m-inbox-item__kind,
	time {
		font-size: 0.8125rem;
	}
	.actionable {
		color: var(--accent-ink);
	}
	time {
		grid-column: 2;
		white-space: normal;
		text-align: start;
		justify-items: start;
	}
	.actions {
		display: flex;
		gap: 0.5rem;
		align-items: center;
		flex-wrap: wrap;
	}
	p {
		margin: 0;
	}
	summary {
		cursor: pointer;
		margin-bottom: 0.5rem;
	}
	@container (min-width: 36rem) {
		section:not(.home) a {
			grid-template-columns: auto minmax(0, 1fr) auto;
			column-gap: 0.875rem;
			padding-inline: 0.875rem;
		}
		section:not(.home) time {
			grid-column: 3;
			max-width: 10rem;
			text-align: end;
			justify-items: end;
		}
	}
</style>
