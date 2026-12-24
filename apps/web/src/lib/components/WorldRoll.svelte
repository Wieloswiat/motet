<script lang="ts">
	import { notation, type RollResult } from './dice.js';

	let { roll }: { roll: RollResult } = $props();
</script>

<figure class="m-roll__root" aria-label="World roll">
	<figcaption class="m-roll__label">
		<span class="m-roll__what">World roll</span>
		<code class="m-roll__expr">{notation(roll)}</code>
	</figcaption>
	<ol class="m-roll__dice" aria-label="Dice faces">
		{#each roll.faces as face, index (index)}
			<li class="m-roll__die">{face}</li>
		{/each}
	</ol>
	<div class="m-roll__total"><span class="m-visually-hidden">Total </span>{roll.total}</div>
</figure>
