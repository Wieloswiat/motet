<script lang="ts">
	import type { Snippet } from 'svelte';
	import type { Entry } from './api.js';
	import { calendarDate, deviceZone, weeks, type Period } from './schedule.js';

	let {
		entries,
		rows,
		zone,
		period = $bindable(),
		filtered
	}: {
		entries: Entry[];
		rows: Snippet<[Entry[]]>;
		zone: string;
		period: Period | undefined;
		filtered: boolean;
	} = $props();

	const timeZone = $derived(zone || deviceZone());
	const project = $derived(calendarDate(timeZone));

	const ordered = $derived(
		entries
			.map((entry) => {
				const start = Date.parse(entry.content.startsAt ?? '');

				return { entry, start, ...project(start) };
			})
			.sort((a, b) => a.start - b.start)
	);

	let now = $state(Date.now());
	const today = $derived(project(now));
	const upcoming = $derived(ordered.filter(({ start }) => start > now));
	const past = $derived(ordered.slice(0, ordered.length - upcoming.length).reverse());

	$effect(() => {
		const next = upcoming[0]?.start;

		if (!period && next === undefined) return;

		// Refresh today's marker only in the calendar. A distant start can
		// exceed the browser's maximum timeout, so wake at least daily.
		const delay = Math.min(period ? 60_000 : 86_400_000, (next ?? Infinity) - Date.now());
		const timer = window.setTimeout(() => (now = Date.now()), delay);

		return () => window.clearTimeout(timer);
	});

	const months = $derived([...new Set(ordered.map(({ month }) => month))]);
	const nearest = $derived(upcoming[0]?.month ?? months[months.length - 1]);
	const month = $derived(period && months.includes(period.month) ? period.month : nearest);
	const index = $derived(months.indexOf(month));
	const inMonth = $derived(ordered.filter((item) => item.month === month));
	const byDay = $derived(Map.groupBy(inMonth, (item) => item.day));

	const selected = $derived(
		period?.month === month && period.day && byDay.has(period.day) ? period.day : undefined
	);

	const visible = $derived((selected && byDay.get(selected)) || inMonth);

	const first = new Intl.Locale(navigator.language).getWeekInfo?.().firstDay ?? 1;
	const days = ['Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat'];
	const weekdays = days.slice(first).concat(days.slice(0, first));

	const monthLabel = new Intl.DateTimeFormat('en', {
		timeZone: 'UTC',
		year: 'numeric',
		month: 'long'
	});

	const dayLabel = $derived(new Intl.DateTimeFormat('en', { timeZone, dateStyle: 'full' }));

	function count(n: number) {
		return `${n} ${n === 1 ? 'session' : 'sessions'}`;
	}
</script>

{#if entries.length}
	<div class="tools">
		<span class="m-meta">Times in {timeZone}</span>
		<button
			type="button"
			class="m-button m-button--variant_outline m-button--size_sm"
			aria-expanded={!!period}
			onclick={() => (period = period ? undefined : { month: nearest })}
		>
			<span class="m-icon" aria-hidden="true"
				>{period ? 'format_list_bulleted' : 'calendar_month'}</span
			>
			{period ? 'All dates' : 'Calendar'}
		</button>
	</div>
	{#if period}
		<div class="calendar">
			<div class="tools">
				<button
					type="button"
					class="m-icon-button m-icon-button--variant_standard"
					aria-label="Previous month with sessions"
					disabled={index === 0}
					onclick={() => (period = { month: months[index - 1] })}
				>
					<span class="m-icon" aria-hidden="true">chevron_left</span>
				</button>
				<select
					aria-label="Month with sessions"
					autocomplete="off"
					value={month}
					onchange={(event) => (period = { month: Number(event.currentTarget.value) })}
				>
					{#each months as value (value)}
						<option {value}>{monthLabel.format(value)}</option>
					{/each}
				</select>
				<button
					type="button"
					class="m-icon-button m-icon-button--variant_standard"
					aria-label="Next month with sessions"
					disabled={index === months.length - 1}
					onclick={() => (period = { month: months[index + 1] })}
				>
					<span class="m-icon" aria-hidden="true">chevron_right</span>
				</button>
			</div>
			<table class="m-calendar__grid" aria-label={monthLabel.format(month)}>
				<thead>
					<tr>
						{#each weekdays as weekday (weekday)}
							<th class="m-calendar__weekday" scope="col">{weekday}</th>
						{/each}
					</tr>
				</thead>
				<tbody>
					{#each weeks(month, first) as week, i (i)}
						<tr>
							{#each week as day, j (j)}
								{@const sessions = byDay.get(day)}
								<td aria-current={month === today.month && day === today.day ? 'date' : undefined}>
									{#if sessions}
										<button
											class="m-calendar__day"
											type="button"
											aria-pressed={day === selected}
											aria-label={`${dayLabel.format(sessions[0].start)} · ${count(sessions.length)}`}
											onclick={() => (period = day === selected ? { month } : { month, day })}
											>{day}</button
										>
									{:else if day}{day}{/if}
								</td>
							{/each}
						</tr>
					{/each}
				</tbody>
			</table>
		</div>
		<h3 aria-live="polite">
			{selected ? dayLabel.format(visible[0].start) : monthLabel.format(month)} · {count(
				visible.length
			)}{filtered ? ' matching your search' : ''}
		</h3>
		{@render rows(visible.map((item) => item.entry))}
	{:else}
		{#if upcoming.length}<h3>Upcoming</h3>
			{@render rows(upcoming.map((item) => item.entry))}
		{:else}<p>
				{filtered ? 'No upcoming sessions match your search.' : 'No upcoming sessions.'}
			</p>{/if}
		{#if past.length}<h3>Past sessions</h3>
			{@render rows(past.map((item) => item.entry))}{/if}
	{/if}
{:else}
	<p>No sessions yet.</p>
{/if}

<style>
	.tools {
		display: flex;
		align-items: center;
		gap: 8px;
		flex-wrap: wrap;
	}
	.m-meta {
		margin-inline-end: auto;
		white-space: normal;
	}
	.calendar {
		width: min(100%, 24rem);
		justify-self: center;
	}
	select {
		flex: 1;
		min-width: 0;
		padding-inline: 10px;
		min-height: var(--control-h);
		border: 1px solid var(--line);
		border-radius: var(--radius-control);
		background: var(--surface-raised);
		color: var(--ink);
		text-align: center;
	}
	table {
		table-layout: fixed;
		width: 100%;
		margin-block-start: 8px;
	}
	th.m-calendar__weekday {
		width: auto;
	}
	td {
		text-align: center;
		vertical-align: middle;
		height: 40px;
		font: var(--text-ui-label);
		color: var(--ink-muted);
	}
	td[aria-current] {
		outline: 1px solid var(--accent-ink);
		border-radius: var(--radius-control);
	}
	button.m-calendar__day {
		width: 100%;
		font-weight: 700;
		text-decoration: underline;
		text-underline-offset: 3px;
		background: var(--accent-soft);
		color: var(--on-accent-soft);
	}
	button.m-calendar__day[aria-pressed='true'] {
		text-decoration-style: double;
		color: var(--on-accent);
		background: var(--accent);
	}
	h3 {
		font: var(--text-ui-label);
		color: var(--ink-muted);
	}
</style>
