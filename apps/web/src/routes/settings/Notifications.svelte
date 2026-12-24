<script lang="ts">
	import { resolve } from '$app/paths';
	import LocalChoice from '#lib/components/LocalChoice.svelte';
	import LocalSwitch from '#lib/components/LocalSwitch.svelte';
	import SettingsForm from '#lib/inbox/SettingsForm.svelte';
	import Subscriptions from '#lib/inbox/Subscriptions.svelte';
	import { levels, type Save } from '#lib/inbox/client.js';
	import { timeZones } from '#lib/motet/local-preferences.svelte.js';

	let { did }: { did: string } = $props();
	let issue = $state('');

	function clearUnavailable(count: number, save: Save) {
		if (
			!confirm(
				'Clear all watches and exceptions for currently unavailable Worlds and scenes? ' +
					'This cannot be undone, even if they become public again.'
			)
		)
			return;

		save({ clearUnavailable: count });
	}

	function quietHours(event: SubmitEvent & { currentTarget: HTMLFormElement }, save: Save) {
		event.preventDefault();
		const data = new FormData(event.currentTarget);
		const quietStart = String(data.get('start'));
		const quietEnd = String(data.get('end'));
		issue = '';

		if (quietStart === quietEnd) {
			issue = 'Choose a different time to end quiet hours.';

			return;
		}

		save({ quietStart, quietEnd, timeZone: String(data.get('zone')) });
	}
</script>

<SettingsForm {did}>
	{#snippet children(settings, save)}
		<section>
			<h3>What to tell you about</h3>
			<p>These defaults apply to public posts. A World or a single scene can override them.</p>
			<div class="row">
				<span class="m-icon" aria-hidden="true">theater_comedy</span>
				<LocalChoice
					label="Worlds you’ve posted in"
					value={settings.player}
					options={levels}
					choose={(player) => save({ player })}
				/>
			</div>
			<div class="row">
				<span class="m-icon" aria-hidden="true">visibility</span>
				<LocalChoice
					label="Scenes and Worlds you watch"
					value={settings.watching}
					options={settings.watching === 'replies'
						? levels
						: levels.filter(([id]) => id !== 'replies')}
					choose={(watching) => save({ watching })}
				/>
			</div>
		</section>
		<section>
			<h3>How to reach you</h3>
			<div class="row">
				<span class="m-icon" aria-hidden="true">inbox</span>
				<a href={resolve('/inbox')}>Inbox</a>
				<span class="m-field__help">Always on</span>
			</div>
			<p>
				Email and push delivery aren’t available yet. Saving quiet hours doesn’t turn either on.
			</p>
			{#if ['now', 'daily', 'weekly'].includes(settings.email)}
				<div class="row">
					<span class="m-icon" aria-hidden="true">mail</span>
					<LocalChoice
						label="Email preference"
						value={settings.email}
						options={[
							['now', 'Right away'],
							['daily', 'Daily'],
							['weekly', 'Weekly'],
							['off', 'Off']
						]}
						choose={(email) => save({ email })}
					/>
				</div>
			{/if}
			{#if settings.push}
				<LocalSwitch
					label="Push preference"
					checked={settings.push}
					change={() => save({ push: false })}
				/>
			{/if}
			<details>
				<summary
					><span class="m-icon" aria-hidden="true">bedtime</span> <span>Quiet hours</span>
					<span class="m-field__help"
						>{settings.quietStart
							? `${settings.quietStart}–${settings.quietEnd} · ${settings.timeZone}`
							: 'Off'}</span
					></summary
				>
				{#key `${settings.quietStart}/${settings.quietEnd}/${settings.timeZone}`}
					<form onsubmit={(event) => quietHours(event, save)}>
						<label class="m-field__root"
							><span class="m-field__label">From</span><input
								class="m-field__control"
								type="time"
								required
								name="start"
								value={settings.quietStart ?? '22:00'}
							/></label
						>
						<label class="m-field__root"
							><span class="m-field__label">To</span><input
								class="m-field__control"
								type="time"
								required
								name="end"
								value={settings.quietEnd ?? '08:00'}
							/></label
						>
						<label class="m-field__root"
							><span class="m-field__label">Time zone</span>
							<select class="m-field__control" required name="zone" value={settings.timeZone}>
								{#if !timeZones.includes(settings.timeZone)}<option value={settings.timeZone}
										>{settings.timeZone}</option
									>{/if}
								{#each timeZones as zone (zone)}<option value={zone}
										>{zone.replaceAll('_', ' ')}</option
									>{/each}
							</select>
						</label>
						<button class="m-button m-button--variant_outline m-button--size_sm" type="submit"
							>Save quiet hours</button
						>
						{#if settings.quietStart}
							<button
								class="m-button m-button--variant_text m-button--size_sm"
								type="button"
								onclick={() => {
									issue = '';
									save({ quietStart: '', quietEnd: '' });
								}}>Turn off quiet hours</button
							>
						{/if}
						{#if issue}<p role="alert">{issue}</p>{/if}
					</form>
				{/key}
			</details>
		</section>
		<section>
			<h3>Watching and exceptions</h3>
			{#if settings.unavailable}
				{@const count = settings.unavailable}
				<div class="row unavailable">
					<p>
						Unavailable Worlds and scenes still use {count} of your 100 watches and exceptions.
					</p>
					<button
						class="m-button m-button--variant_outline m-button--tone_danger m-button--size_sm"
						type="button"
						onclick={() => clearUnavailable(count, save)}>Clear unavailable</button
					>
				</div>
			{/if}
			{#if settings.subscriptions.length}
				<Subscriptions entries={settings.subscriptions} {save} showWorld />
			{:else if !settings.unavailable}
				<p>No exceptions. Use Watch in a World or Notify me in a scene.</p>
			{/if}
		</section>
	{/snippet}
</SettingsForm>

<style>
	section {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 8px;
	}
	h3 {
		margin: 0;
		font: 600 16px/22px var(--font-ui);
	}
	p {
		margin: 0;
		color: var(--ink-muted);
		font: 400 14px/20px var(--font-ui);
	}
	.row,
	form {
		display: flex;
		align-items: center;
		gap: 12px;
		padding-block: 14px;
	}
	.row {
		border-bottom: 1px solid var(--line);
	}
	.unavailable {
		flex-wrap: wrap;
	}
	.unavailable p {
		flex: 1 1 260px;
	}
	.row > .m-icon,
	summary .m-icon {
		color: var(--ink-muted);
	}
	.row > .m-field__help {
		margin-inline-start: auto;
	}
	a {
		color: var(--accent-ink);
		font-weight: 600;
	}
	summary {
		cursor: pointer;
		padding-block: 12px;
		font-weight: 600;
		overflow-wrap: anywhere;
	}
	summary .m-field__help {
		display: inline;
	}
	summary span {
		vertical-align: middle;
		margin-inline: 4px;
	}
	form {
		flex-wrap: wrap;
		align-items: end;
	}
	label,
	select {
		min-width: 0;
		max-width: 100%;
	}
</style>
