<script lang="ts">
	import type { at_motet_pilot_worlddefs as defs } from '@motet/lexicons';

	let { announcement = $bindable() }: { announcement?: defs.Announcement } = $props();
</script>

<div>
	<p>Pin a message to the World overview.</p>
	<label class="m-field__root"
		><span class="m-field__label">Announcement title</span>
		<span class="m-input__root"
			><input
				class="m-input__control"
				maxlength="240"
				value={announcement?.title ?? ''}
				oninput={(e) =>
					(announcement = { title: e.currentTarget.value, body: announcement?.body ?? '' })}
			/></span
		>
	</label>
	<label class="m-textarea__root"
		><span class="m-field__label">Message</span>
		<textarea
			class="m-textarea__control m-textarea__control--face_reading"
			rows="6"
			maxlength="3000"
			value={announcement?.body ?? ''}
			oninput={(e) =>
				(announcement = { title: announcement?.title ?? '', body: e.currentTarget.value })}
		></textarea>
	</label>
	{#if announcement}
		<button
			type="button"
			class="m-button m-button--variant_text"
			onclick={() => (announcement = undefined)}>Clear announcement</button
		>
	{/if}
</div>

<style>
	div {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 16px;
	}
	button {
		justify-self: start;
	}
</style>
