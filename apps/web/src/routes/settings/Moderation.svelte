<script lang="ts">
	import { clearOnLeave } from '#lib/moderation/api.js';
	import SafetyPanel from '#lib/moderation/SafetyPanel.svelte';
	import Reports from '#lib/moderation/Reports.svelte';

	let { actor }: { actor: string } = $props();
	let available = $state<boolean>();
	let moderator = $state(false);
	let review = $state(false);
	let stale = $state(false);

	clearOnLeave(() => (stale = true));

	function access(canReview: boolean, canSend?: boolean) {
		available = canSend;
		moderator = canReview;

		if (!moderator) review = false;
	}
</script>

<svelte:document
	onvisibilitychange={() => {
		if (document.hidden) review = false;
	}}
/>

{#if stale}
	<p role="alert">Reload to check your account.</p>
{:else}
	<div class="moderation">
		<section aria-labelledby="services">
			<h3 id="services">Moderation services</h3>
			<div class="service">
				<span class="m-avatar m-avatar--kind_account m-avatar--size_md" aria-hidden="true"
					><span class="m-icon">shield</span></span
				>
				<div>
					<strong>Motet moderation</strong>
					<p>Reports of accounts and public posts go only to Motet’s operator, not to Worlds.</p>
					{#if available === false}<p role="status">
							No operator is available to take new reports from this account.
						</p>{/if}
				</div>
				{#if moderator}<button
						class="m-button m-button--variant_tonal m-button--size_sm"
						aria-expanded={review}
						type="button"
						onclick={() => (review = !review)}>{review ? 'Hide queue' : 'Open review queue'}</button
					>{/if}
			</div>
		</section>
		{#if review}<Reports {actor} review />{/if}
		<SafetyPanel {actor} />
		<Reports {actor} onAccess={access} />
	</div>
{/if}

<style>
	.moderation {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 28px;
		max-width: 680px;
		overflow-wrap: anywhere;
	}
	h3 {
		margin: 0;
		font: 600 16px/22px var(--font-ui);
	}
	.service {
		display: flex;
		align-items: center;
		flex-wrap: wrap;
		gap: 12px;
		padding: 14px 0;
		border-bottom: 1px solid var(--line);
	}
	.service div {
		flex: 1 1 200px;
	}
	p {
		margin: 2px 0;
		color: var(--ink-muted);
		font: 400 14px/20px var(--font-ui);
	}
</style>
