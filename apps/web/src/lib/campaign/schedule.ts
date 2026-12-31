export const answers = [
	['yes', 'Going'],
	['maybe', 'Maybe'],
	['no', 'Not going']
];

export function deviceZone() {
	return new Intl.DateTimeFormat().resolvedOptions().timeZone;
}

export interface Period {
	month: number;
	day?: number;
}

// Project each instant into the reader’s zone first. Use UTC only to do
// calendar arithmetic on those dates, where a day always has 24 hours.
export function calendarDate(timeZone: string) {
	const formatter = new Intl.DateTimeFormat('en', {
		timeZone,
		year: 'numeric',
		month: 'numeric',
		day: 'numeric',
		era: 'short'
	});

	return (instant: number) => {
		const parts = formatter.formatToParts(instant);
		const field = (type: string) => parts.find((part) => part.type === type)?.value;
		const year = Number(field('year'));
		const first = new Date(0);

		const month = first.setUTCFullYear(
			field('era') === 'BC' ? 1 - year : year,
			Number(field('month')) - 1,
			1
		);

		return { month, day: Number(field('day')) };
	};
}

export function weeks(month: number, firstDay: number) {
	const start = new Date(month);
	const offset = (start.getUTCDay() - firstDay + 7) % 7;
	const end = new Date(month);
	end.setUTCMonth(end.getUTCMonth() + 1, 0);
	const days = end.getUTCDate();

	return Array.from({ length: Math.ceil((offset + days) / 7) }, (_, week) =>
		Array.from({ length: 7 }, (_, column) => {
			const day = week * 7 + column - offset + 1;

			return day >= 1 && day <= days ? day : 0;
		})
	);
}
