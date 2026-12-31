<script module lang="ts">
	export type Panel =
		'Overview' | 'Play' | 'Characters' | 'Lore' | 'Away' | 'Campaign' | 'GM desk' | 'Manage World';

	const tabs: Panel[] = [
		'Overview',
		'Play',
		'Characters',
		'Lore',
		'Campaign',
		'Away',
		'GM desk',
		'Manage World'
	];
</script>

<script lang="ts">
	import WorldId from '#lib/components/WorldId.svelte';

	let {
		world,
		name,
		handle,
		active,
		owner,
		gm = false,
		archived,
		disabled,
		onchange,
		onleave
	}: {
		world: string;
		name: string;
		handle?: string;
		active: Panel;
		owner: boolean;
		gm?: boolean;
		archived: boolean;
		disabled: boolean;
		onchange: (panel: Panel) => void;
		onleave: () => void;
	} = $props();

	function reveal(button: HTMLButtonElement) {
		const bar = button.parentElement;

		if (!bar) return;
		const end = button.offsetLeft + button.offsetWidth;

		if (button.offsetLeft < bar.scrollLeft) bar.scrollLeft = button.offsetLeft;
		else if (end > bar.scrollLeft + bar.clientWidth) bar.scrollLeft = end - bar.clientWidth;
	}
</script>

<header class="m-masthead__root">
	<div class="identity">
		<span class="m-avatar m-avatar--kind_world logo" aria-hidden="true"
			>{Array.from(name)[0]?.toUpperCase()}</span
		>
		<div class="titles">
			{#if active === 'Overview'}
				<h1 class="m-masthead__title" dir="auto" tabindex="-1" data-member-heading>{name}</h1>
			{:else}
				<p class="m-masthead__title" dir="auto">{name}</p>
			{/if}
			<div class="m-masthead__byline">
				{#if handle && handle !== name}<bdi>@{handle}</bdi>{/if}
				<span class="m-meta"><span class="m-icon" aria-hidden="true">lock</span> Members only</span>
				<WorldId did={world} />
				{#if archived}<span class="m-meta">Archived</span>{/if}
			</div>
		</div>
		<button
			type="button"
			class="m-icon-button m-icon-button--variant_standard"
			aria-label="Back to member access"
			title="Back to member access"
			onclick={onleave}
			{disabled}
		>
			<span class="m-icon" aria-hidden="true">switch_account</span>
		</button>
	</div>
	<nav class="m-tabs__root" aria-label="World">
		{#each tabs as tab (tab)}
			{#if (tab !== 'Manage World' || owner) && (tab !== 'GM desk' || (!owner && gm))}
				<button
					class="m-tabs__tab"
					type="button"
					{disabled}
					aria-current={active === tab ? 'page' : undefined}
					{@attach active === tab ? reveal : undefined}
					onclick={() => onchange(tab)}>{tab}</button
				>
			{/if}
		{/each}
	</nav>
</header>

<style>
	header {
		width: 100%;
		min-width: 0;
		overflow-wrap: anywhere;
	}
	.identity {
		display: flex;
		align-items: center;
		gap: 16px;
		padding-block: 12px;
	}
	.logo {
		--avatar-size: 56px;
		font: var(--display-weight) 26px/1 var(--font-display);
	}
	.titles {
		flex: 1;
		min-width: 0;
	}
	.m-masthead__title {
		display: block;
		font-size: calc(clamp(24px, 3vw, 32px) * var(--display-adjust, 1));
	}
	.m-masthead__byline {
		margin-top: 2px;
		gap: 0 14px;
	}
	nav {
		position: relative;
		max-width: 100%;
		overflow-x: auto;
	}
	.m-tabs__tab {
		flex: none;
	}
	@media (max-width: 640px) {
		.identity {
			gap: 10px;
		}
		.logo {
			--avatar-size: 40px;
			font-size: 20px;
		}
		.m-masthead__byline {
			gap: 0 9px;
		}
	}
</style>
