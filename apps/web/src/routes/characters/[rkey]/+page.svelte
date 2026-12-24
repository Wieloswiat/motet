<script lang="ts">
	import { accountLabel } from '#lib/components/accounts.js';
	import CharacterSheet from '../CharacterSheet.svelte';
	import CardActions from './CardActions.svelte';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();
</script>

<CharacterSheet card={data.card} player={accountLabel(data.player)} author={data.player.did} own>
	{#key `${data.card.uri}#${data.card.cid}`}
		<CardActions card={data.card} player={data.player} />
	{/key}
</CharacterSheet>
