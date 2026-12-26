<script lang="ts">
	import type { at_motet_pilot_listcharacters as list } from '@motet/lexicons';
	import { accountLabel, type Account } from '#lib/components/accounts.js';
	import CharacterMark from './CharacterMark.svelte';
	import { ownerSheet, type CharacterContext } from './context.js';
	import { portraitUrl } from './portrait.js';

	let { player, card, context }: { player: Account; card: list.Card; context?: CharacterContext } =
		$props();
</script>

<article class="m-character__root m-ornamented m-marked">
	<div class="m-character__portrait" aria-hidden="true">
		<CharacterMark name={card.name} src={portraitUrl(player.did, card)} />
	</div>
	<div class="m-character__body">
		<h3 class="m-character__name" dir="auto">{card.name}</h3>
		{#if card.sheet?.epithet || card.summary}<p class="m-character__epithet" dir="auto">
				{card.sheet?.epithet || card.summary}
			</p>{/if}
		<span class="m-character__owner">Played by {accountLabel(player)}</span>
	</div>
	<div class="m-character__foot">
		<span class="m-chip m-chip--kind_fact"
			><span class="m-icon" aria-hidden="true">public</span>Public</span
		>
		<a
			class="m-button m-button--variant_text m-button--size_sm"
			data-sveltekit-preload-data="false"
			href={ownerSheet(player.did, card.rkey, context)}
			>Full card<span class="m-icon" aria-hidden="true">arrow_forward</span></a
		>
	</div>
</article>

<style>
	.m-character__portrait {
		position: relative;
	}
	.m-character__epithet {
		margin: 4px 0 0;
		display: -webkit-box;
		-webkit-box-orient: vertical;
		-webkit-line-clamp: 4;
		line-clamp: 4;
		overflow: hidden;
	}
	.m-character__foot {
		justify-content: space-between;
	}
</style>
