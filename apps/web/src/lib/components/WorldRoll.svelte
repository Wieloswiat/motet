<script lang="ts">
	import { dieGlyph } from '@motet/design/engine';
	import { notation, type RollResult } from './dice.js';

	let { roll, requested }: { roll: RollResult; requested?: boolean } = $props();
	const label = $derived(requested ? 'Requested roll' : 'World roll');
	const polyhedral = $derived(!!dieGlyph(roll.sides, 1));
	let loaded = $state(false);

	// Keep the numbers visible on the server and if the font fails to load.
	$effect(() => {
		if (!polyhedral || loaded || !document.fonts) return;

		void document.fonts.load('1em Dicefont').then(
			(fonts) => (loaded = fonts.length > 0),
			() => (loaded = false)
		);
	});
</script>

<figure class="m-roll__root" aria-label={label}>
	<figcaption class="m-roll__label">
		<span class="m-roll__what">{label}</span>
		<code class="m-roll__expr">{notation(roll)}</code>
	</figcaption>
	<ol class="m-roll__dice" class:polyhedral aria-label="Dice faces">
		{#each roll.faces as face, index (index)}
			{@const glyph = loaded && dieGlyph(roll.sides, face)}
			<li class="m-roll__die" class:m-roll__die--glyph={!!glyph}>
				{#if glyph}<span
						class="m-die"
						title="d{roll.sides}: {face}"
						aria-hidden="true"
						data-glyph={glyph}
					></span>{/if}
				<span class:m-visually-hidden={!!glyph}>{face}</span>
			</li>
		{/each}
	</ol>
	<div class="m-roll__total"><span class="m-visually-hidden">Total </span>{roll.total}</div>
</figure>

<style>
	/* Reserve the recipe's face size so loading the font cannot move the next post. */
	.polyhedral li {
		width: 44px;
		height: 44px;
	}

	/* Keep private-use characters out of copied text. */
	.m-die::before {
		content: attr(data-glyph);
	}

	@container stream (max-width: 460px) {
		figure {
			grid-template-areas: 'label total' 'dice dice';
			column-gap: 8px;
		}
		.m-roll__total {
			padding-inline-start: 8px;
			font-size: 24px;
		}
	}
</style>
