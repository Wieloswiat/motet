<script lang="ts">
	import { resolve } from '$app/paths';
	import { Popover } from '@ark-ui/svelte/popover';
	import LocalChoice from '#lib/components/LocalChoice.svelte';
	import LocalSwitch from '#lib/components/LocalSwitch.svelte';
	import { levels } from './client.js';
	import SettingsForm from './SettingsForm.svelte';
	import Subscriptions from './Subscriptions.svelte';

	let {
		did,
		world,
		scene,
		compact = false
	}: { did: string; world: string; scene?: string; compact?: boolean } = $props();

	const label = $derived(scene ? 'Watch this scene' : 'Watch this World');
</script>

{#snippet form()}
	<SettingsForm {did}>
		{#snippet children(settings, save)}
			{@const entries = settings.subscriptions.filter((entry) => entry.world === world)}
			{@const entry = entries.find((item) => item.scene === scene)}
			{@const scenes = entries.filter((item) => item.scene)}
			{@const inherited = scene ? entries.find((item) => !item.scene)?.level : undefined}
			{@const defaultLevel = entries[0]?.role === 'player' ? settings.player : settings.watching}
			{@const parentLevel = levels.find(([id]) => id === (inherited ?? defaultLevel))}
			{#if !entry && settings.subscriptions.length + (settings.unavailable ?? 0) >= 100}
				<p>
					You’ve reached the limit of 100 watches and exceptions. Remove one in notification
					settings before adding another.
				</p>
			{:else}
				<LocalSwitch
					{label}
					checked={entry?.following ?? false}
					help={scene
						? 'Follow public posts here even if you haven’t played.'
						: 'Follow public scenes without joining.'}
					change={(following) => save({ world, scene, following })}
				/>
				<LocalChoice
					label={scene ? 'Scene notifications' : 'World notifications'}
					value={entry?.level ?? 'inherit'}
					options={[['inherit', scene ? 'Use World setting' : 'Use defaults'], ...levels]}
					choose={(level) => save({ world, scene, level })}
				/>
				<p class="m-field__help">
					{#if entries.length && parentLevel}
						{inherited ? 'World setting' : 'Your default'}: {parentLevel[1]}.
					{/if}
					Applies when you watch or have public posts in this World. Scene settings take priority.
				</p>
			{/if}
			{#if !compact}
				<h3>Scene settings</h3>
				{#if scenes.length}
					<Subscriptions entries={scenes} {save} />
				{:else}
					<p class="m-field__help">Every scene follows the World setting.</p>
				{/if}
			{/if}
			<a
				href={resolve('/settings#notifications')}
				class="m-button m-button--variant_text m-button--size_sm"
				><span class="m-icon" aria-hidden="true">tune</span> Notification settings</a
			>
		{/snippet}
	</SettingsForm>
{/snippet}

{#if compact}
	{#key `${did}/${world}/${scene ?? ''}`}
		<Popover.Root lazyMount unmountOnExit positioning={{ placement: 'bottom-end', gutter: 6 }}>
			<Popover.Trigger
				class={scene
					? 'm-icon-button m-icon-button--variant_standard'
					: 'm-button m-button--variant_text m-button--size_sm'}
				aria-label={scene ? 'Notify me' : 'Watch'}
				title={label}
			>
				<span class="m-icon" aria-hidden="true">{scene ? 'notifications' : 'visibility'}</span>
				{#if !scene}Watch{/if}
			</Popover.Trigger>
			<Popover.Positioner class="watch-anchor">
				<Popover.Content class="m-popover__root watch-panel">
					<div class="m-popover__header">
						<Popover.Title class="m-popover__title">{label}</Popover.Title>
						<Popover.CloseTrigger
							class="m-icon-button m-icon-button--variant_standard"
							aria-label="Close notifications"
							><span class="m-icon" aria-hidden="true">close</span></Popover.CloseTrigger
						>
					</div>
					<div class="m-popover__body">{@render form()}</div>
				</Popover.Content>
			</Popover.Positioner>
		</Popover.Root>
	{/key}
{:else}
	<section aria-labelledby="notifications">
		<h2 id="notifications">Notifications</h2>
		{@render form()}
	</section>
{/if}

<style>
	:global(.watch-anchor) {
		z-index: 20;
	}
	:global(.watch-panel) {
		--popover-w: 350px;
		overflow: auto;
		max-height: calc(100dvh - var(--chrome-offset) - 48px);
	}
	section {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 8px;
	}
	h2 {
		font: 600 20px/28px var(--font-ui);
		margin: 0;
		scroll-margin-top: calc(var(--chrome-offset) + 32px);
	}
	h3 {
		font: 600 16px/22px var(--font-ui);
		margin: 0;
	}
	a {
		justify-self: start;
	}
	p {
		margin: 0;
	}
</style>
