<script lang="ts">
	import { resolve } from '$app/paths';
	import SafePost from '#lib/moderation/SafePost.svelte';
	import { Popover } from '@ark-ui/svelte/popover';
	import { levels, type Item, type Change } from '#lib/inbox/client.js';

	let {
		item,
		busy,
		save,
		date
	}: { date?: string; item: Item; busy: boolean; save: (patch: Change) => void } = $props();

	const player = $derived(item.role === 'player');
	const reply = $derived(item.kind === 'reply');
	let open = $state(false);
	const current = $derived(levels.find(([id]) => id === item.level));
	const target = $derived({ world: item.world, scene: item.scene });

	function choose(patch: Change) {
		open = false;
		save(patch);
	}
</script>

<div class="row">
	<a
		class="m-inbox-item__root m-inbox-item__root--unread_{!item.read}"
		href={resolve(`/w/[world]/play/[scene]?from=${item.epoch}:${item.seq}`, {
			world: encodeURIComponent(item.world),
			scene: encodeURIComponent(item.scene)
		})}
	>
		<span class="m-inbox-item__world"
			><span class="m-avatar m-avatar--kind_world m-avatar--size_sm" aria-hidden="true"
				>{item.worldName.at(0)?.toUpperCase()}</span
			></span
		>
		<span class="m-inbox-item__main">
			<span class="m-inbox-item__kind" class:reply>
				<span class="m-icon" aria-hidden="true">{reply ? 'reply' : 'forum'}</span>
				{reply ? 'Reply to you' : 'Post'}
				<span class="m-inbox-item__in"><bdi>{item.worldName}</bdi></span>
			</span>
			<span class="m-inbox-item__title m-inbox-item__title--unread_{!item.read}">
				{#if !item.read}<span class="m-visually-hidden">Unread: </span>{/if}<bdi>{item.title}</bdi>
			</span>
			{#if item.excerpt}
				<SafePost author={item.author} text={item.excerpt} preview>
					<span class="m-inbox-item__excerpt" dir="auto">{item.excerpt}</span>
				</SafePost>
			{/if}
		</span>
		{#if item.createdAt}<time class="m-inbox-item__side" datetime={item.createdAt}>{date}</time
			>{/if}
	</a>
	<div class="controls">
		<span
			class="m-role"
			title={player ? 'You’ve posted in this World' : 'You watch this World or scene'}
		>
			<span class="m-icon" aria-hidden="true">{player ? 'person' : 'visibility'}</span>{player
				? 'Player'
				: 'Watching'}
		</span>
		{@render menu()}
	</div>
</div>

{#snippet menu()}
	<Popover.Root
		{open}
		onOpenChange={(details) => (open = details.open)}
		lazyMount
		unmountOnExit
		positioning={{ placement: 'bottom-end', gutter: 4 }}
	>
		<Popover.Trigger
			class="m-icon-button m-icon-button--variant_standard"
			disabled={busy}
			aria-label={`Notifications for ${item.title}: ${current?.[1]}`}
			title={`Notifications: ${current?.[1]}`}
		>
			<span class="m-icon" aria-hidden="true">{current?.[2]}</span>
		</Popover.Trigger>
		<Popover.Positioner class="inbox-anchor">
			<Popover.Content class="m-menu__root inbox-actions">
				<Popover.Title class="m-menu__label">Notify me about this scene</Popover.Title>
				{#each levels as [level, label, icon] (level)}
					<button
						class="m-menu__item"
						type="button"
						aria-pressed={item.levelOverride === level}
						onclick={() => choose({ ...target, level })}
					>
						<span class="m-icon" aria-hidden="true">{icon}</span>{label}
						{#if item.levelOverride === level}<span class="m-icon check" aria-hidden="true"
								>check</span
							>{/if}
					</button>
				{/each}
				<button
					class="m-menu__item"
					type="button"
					aria-pressed={!item.levelOverride}
					onclick={() => choose({ ...target, level: 'inherit' })}
				>
					<span class="m-icon" aria-hidden="true">public</span> Use World setting
					{#if !item.levelOverride}<span class="m-icon check" aria-hidden="true">check</span>{/if}
				</button>
				<hr class="m-menu__separator" />
				<button
					class="m-menu__item"
					type="button"
					onclick={() => choose({ ...target, following: !item.following })}
				>
					<span class="m-icon" aria-hidden="true">visibility</span>{item.following
						? 'Stop watching scene'
						: 'Watch scene'}
				</button>
				<button
					class="m-menu__item"
					type="button"
					onclick={() => choose({ id: item.id, read: !item.read })}
				>
					<span class="m-icon" aria-hidden="true"
						>{item.read ? 'mark_chat_unread' : 'mark_email_read'}</span
					>
					{item.read ? 'Mark as unread' : 'Mark as read'}
				</button>
			</Popover.Content>
		</Popover.Positioner>
	</Popover.Root>
{/snippet}

<style>
	:global(.inbox-anchor) {
		z-index: 20;
	}
	:global(.inbox-actions) {
		width: 280px;
		max-height: calc(100dvh - var(--chrome-offset) - 48px);
		overflow: auto;
	}
	.check {
		margin-inline-start: auto;
	}
	.row {
		display: grid;
		grid-template-columns: minmax(0, 1fr) auto;
		align-items: start;
		box-shadow: inset 0 -1px 0 var(--line);
	}
	.row:hover {
		background-color: color-mix(in oklab, var(--ink) 4%, transparent);
	}
	a.m-inbox-item__root {
		box-shadow: none;
		overflow-wrap: anywhere;
	}
	.reply {
		color: var(--accent-ink);
	}
	.controls {
		display: flex;
		align-items: center;
		gap: 6px;
		padding: 4px 4px 0 0;
	}
	time.m-inbox-item__side {
		max-width: 145px;
		white-space: normal;
		text-align: end;
	}
	@media (max-width: 760px) {
		a.m-inbox-item__root {
			grid-template-columns: 28px minmax(0, 1fr);
			column-gap: 8px;
			padding-inline: 8px;
		}
		time.m-inbox-item__side {
			grid-column: 2;
			justify-items: start;
			text-align: start;
			max-width: none;
			margin-top: 4px;
		}
		.m-role {
			display: none;
		}
	}
</style>
