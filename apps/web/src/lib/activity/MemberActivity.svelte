<script lang="ts">
	import PinnedAnnouncements from '#lib/campaign/PinnedAnnouncements.svelte';
	import LocalSwitch from '#lib/components/LocalSwitch.svelte';
	import RenewSession from '#lib/components/RenewSession.svelte';
	import { readerFilters } from '#lib/moderation/reading.js';
	import { localPreferences } from '#lib/motet/local-preferences.svelte.js';
	import { memberFeed, type Row } from './member-feed.svelte.js';

	let {
		actor,
		filter = 'all',
		fromMenu = false
	}: {
		actor: string;
		filter?: 'all' | 'needs' | 'unread';
		fromMenu?: boolean;
	} = $props();

	const filters = readerFilters();
	const prefs = localPreferences();

	const feed = memberFeed(
		() => actor,
		() => fromMenu
	);

	const { directory, preference } = feed;
	const page = $derived(directory.page);
	const expanded = $derived(!!page || directory.busy || !!directory.issue || feed.renew);

	const visible = $derived(
		feed.rows.filter((row) => !row.failed && (!row.invited || filter !== 'unread'))
	);

	function change(enabled: boolean) {
		if (preference.save(enabled) && enabled && !expanded) void feed.check(undefined, true);
	}
</script>

{#snippet scenes(row: Row)}
	{#if row.page}
		{@const entries = row.page.entries.filter(
			(entry) => filter === 'all' || (filter === 'needs' ? entry.yourTurn : entry.unread)
		)}
		{#each entries as entry (entry.choice)}
			<button
				class="m-page__navItem scene"
				type="button"
				onclick={() => feed.open(row, entry.choice)}
			>
				<span
					><bdi>{entry.label || 'Unnamed scene'}</bdi> ·
					<code>{entry.code}</code></span
				>
				<span class="status">
					{#if entry.yourTurn}<strong>Your turn</strong>{/if}
					{#if entry.unread}<strong>Unread posts</strong>{/if}
					{#if entry.dueAt}<time datetime={entry.dueAt}>Due {prefs.dateLabel(entry.dueAt)}</time
						>{/if}
				</span>
			</button>
		{:else}
			<p>No matching activity on this page.</p>
		{/each}
		{#if row.page.cursor}<button
				class="m-button m-button--variant_text m-button--size_sm"
				type="button"
				onclick={() => feed.load(row)}>First scenes</button
			>{/if}
		{#if row.page.next}<button
				class="m-button m-button--variant_text m-button--size_sm"
				type="button"
				onclick={() => feed.load(row, row.page?.next)}>More scenes</button
			>{/if}
	{:else}<p role="status">Checking scenes…</p>{/if}
{/snippet}

{#snippet destination(row: Row)}
	<button type="button" class="m-page__navItem destination" onclick={() => feed.open(row)}>
		<span class="m-icon" aria-hidden="true">{row.invited ? 'mail' : 'groups'}</span>
		<span>
			{#if row.invited}<strong>View invitation · </strong>{/if}<bdi>{row.name}</bdi>
			<small><bdi>{row.address}</bdi></small>
		</span>
		<span class="m-icon" aria-hidden="true">chevron_right</span>
	</button>
{/snippet}

{#if feed.available}
	<section aria-label="Private activity" class:expanded>
		{#if !expanded}
			<button class="m-button m-button--variant_tonal" type="button" onclick={() => feed.check()}>
				<span class="m-icon" aria-hidden="true">lock</span>Check private activity
			</button>
		{:else if !fromMenu}<header>
				<h2><span class="m-icon" aria-hidden="true">lock</span> Private activity</h2>
				<button
					class="m-button m-button--variant_text m-button--size_sm"
					type="button"
					onclick={feed.hide}
				>
					{directory.busy ? 'Cancel' : 'Hide activity'}
				</button>
			</header>{/if}
		{#if !fromMenu}
			{#if preference.enabled !== undefined}
				<LocalSwitch
					label="Show private activity automatically on this browser"
					help="For this account on Home and Inbox. Stays on after sign-out. Avoid on shared devices."
					checked={preference.enabled}
					{change}
				/>
			{/if}
			{#if preference.issue}<p role="alert">{preference.issue}</p>{/if}
		{/if}
		{#if expanded}
			{#if directory.busy}
				<p role="status">Checking memberships…</p>
			{:else if feed.renew}
				<p role="status">Update permissions to check private activity.</p>
				<RenewSession {actor} />
			{:else if directory.issue}
				<p role="alert">Couldn’t load your memberships. Check your account and try again.</p>
				<button
					class="m-button m-button--variant_text"
					type="button"
					onclick={() => feed.check(directory.cursor)}>Try again</button
				>
			{:else if page}
				<p>Only saving your place marks private posts read. They never trigger email reminders.</p>
				{#if feed.rows.some((row) => row.failed)}
					<p role="status">Couldn’t confirm access to some Worlds. Refresh to check again.</p>
				{:else if !visible.length}
					<p role="status">No private activity to show on this page.</p>
				{/if}
				<div class="worlds">
					{#each visible as row (row.did)}
						<div class="world">
							{@render destination(row)}
							{#if !row.invited}
								{@render scenes(row)}
								{@const safety = filters()}
								{#if row.page && safety && filter === 'all'}
									<PinnedAnnouncements
										{actor}
										world={row.did}
										membersOnly
										filters={safety}
										onDenied={feed.hide}
									/>
								{/if}
							{/if}
						</div>
					{/each}
				</div>
				{#if feed.failed}<p role="alert">Couldn’t open that World. Try again.</p>{/if}
				<div class="status">
					<button
						class="m-button m-button--variant_text m-button--size_sm"
						type="button"
						onclick={() => feed.check()}
					>
						{directory.cursor ? 'First Worlds' : 'Refresh activity'}
					</button>
					{#if page.cursor}<button
							class="m-button m-button--variant_text m-button--size_sm"
							type="button"
							onclick={() => feed.check(page?.cursor)}>More Worlds</button
						>{/if}
				</div>
			{/if}
		{/if}
	</section>
{/if}

<style>
	section {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 8px;
		min-width: 0;
		font: 400 14px/20px var(--font-ui);
		color: var(--ink-muted);
	}
	section > button {
		justify-self: start;
	}
	.expanded {
		padding: 0.75rem;
		background: var(--surface-quiet);
		border-radius: var(--radius-md);
	}
	header,
	.status,
	h2 {
		display: flex;
		align-items: center;
		flex-wrap: wrap;
		gap: 4px 12px;
	}
	h2 {
		color: var(--ink);
		margin: 0 auto 0 0;
		font: 600 15px/21px var(--font-ui);
	}
	p {
		margin: 4px 0;
	}
	.worlds {
		display: grid;
		grid-template-columns: repeat(auto-fit, minmax(min(20rem, 100%), 1fr));
		gap: 8px 20px;
	}
	.world {
		min-width: 0;
		border-top: 1px solid var(--line);
	}
	.m-page__navItem {
		width: 100%;
		display: grid;
		text-align: start;
		min-height: 44px;
		height: auto;
		white-space: normal;
		overflow-wrap: anywhere;
		padding: 8px;
	}
	.destination {
		grid-template-columns: auto minmax(0, 1fr) auto;
		font-weight: 600;
	}
	.scene {
		grid-template-columns: minmax(0, 1fr);
		gap: 2px;
	}
	strong {
		color: var(--accent-ink);
	}
	.status,
	code,
	small {
		font-weight: 400;
		font-size: 13px;
		color: var(--ink-muted);
	}
</style>
