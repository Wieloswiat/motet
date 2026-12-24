<script lang="ts">
	import { resolve } from '$app/paths';
	import CharacterSheet from '../../../CharacterSheet.svelte';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();
</script>

<CharacterSheet
	card={data.card}
	player={data.author}
	author={data.author}
	actor={data.session?.did}
>
	{#if data.session?.did === data.author}
		<a
			class="m-button m-button--variant_tonal"
			href={resolve('/characters/[rkey]', { rkey: data.card.rkey })}>Manage card</a
		>
	{/if}
</CharacterSheet>
