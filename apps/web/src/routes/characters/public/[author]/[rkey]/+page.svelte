<script lang="ts">
	import CharacterSheet from '../../../CharacterSheet.svelte';
	import { ownerSheet } from '../../../context.js';
	import SheetBody from '../../../SheetBody.svelte';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();
</script>

<CharacterSheet>
	{#key data.card.uri}
		<SheetBody card={data.card} player={data.author} author={data.author} actor={data.session?.did}>
			{#if data.session?.did === data.author}
				<a class="m-button m-button--variant_tonal" href={ownerSheet(data.author, data.card.rkey)}
					>Manage card</a
				>
			{/if}
		</SheetBody>
	{/key}
</CharacterSheet>
