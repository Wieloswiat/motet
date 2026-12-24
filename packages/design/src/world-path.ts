const parameters = new Map([
	['M', 2],
	['L', 2],
	['H', 1],
	['V', 1],
	['C', 6],
	['S', 4],
	['Q', 4],
	['T', 2],
	['A', 7],
	['Z', 0]
]);

/** The engine embeds d in an SVG attribute inside a CSS URL. Match the host's bounded path grammar. */
export function pathData(value: unknown): value is string {
	if (
		// oxlint-disable-next-line anti-slop/no-runtime-typeof -- Untrusted JSON or frame message.
		typeof value !== 'string' ||
		value.length > 4000 ||
		!/^[Mm][MmLlHhVvCcSsQqTtAaZz0-9eE.,+ -]*$/.test(value)
	)
		return false;
	const number = /[+-]?(?:\d+\.?\d*|\.\d+)(?:[eE][+-]?\d+)?/y;
	let command = '';
	let index = 0;

	const spaces = () => {
		while (value[index] === ' ') index++;
	};

	while (index < value.length) {
		const next = value.charAt(index).toUpperCase();
		const repeat = !parameters.has(next);

		if (!repeat) {
			command = next;
			index++;
			spaces();
		}

		const count = parameters.get(command);

		if (count === undefined || (repeat && count === 0)) return false;

		for (let i = 0; i < count; i++) {
			if ((repeat || i > 0) && value[index] === ',') {
				// The host's SVG parser requires commas immediately after arc flags.
				if (command === 'A' && (i === 4 || i === 5) && value[index - 1] === ' ') return false;
				index++;
				spaces();
			}

			if (command === 'A' && (i === 3 || i === 4)) {
				if (value[index] !== '0' && value[index] !== '1') return false;
				index++;
			} else {
				number.lastIndex = index;
				const token = number.exec(value);

				if (!token) return false;
				const coordinate = Number(token[0]);

				if (Math.abs(coordinate) > 1_000_000 || (command === 'A' && i < 2 && coordinate < 0))
					return false;
				index = number.lastIndex;
			}

			spaces();
		}
	}

	return true;
}
