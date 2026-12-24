<script lang="ts">
	let {
		label,
		help = '',
		checked,
		change
	}: {
		label: string;
		help?: string;
		checked: boolean;
		change: (checked: boolean) => void;
	} = $props();

	const description = $props.id();
</script>

<label>
	<span>
		<strong>{label}</strong>
		<span class="m-field__help" id={description}>{help}</span>
	</span>
	<button
		type="button"
		class="m-switch__root"
		role="switch"
		aria-label={label}
		aria-checked={checked}
		aria-describedby={description}
		onclick={() => change(!checked)}
	>
		<span class="m-switch__thumb"></span>
	</button>
</label>

<style>
	label {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 16px;
		cursor: pointer;
		padding-block: 14px;
		border-bottom: 1px solid var(--line);
	}
	label > span {
		display: grid;
		gap: 2px;
	}
</style>
