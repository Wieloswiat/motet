let lastMicros = 0;

export function nextTid(): string {
	// Keep timestamps distinct across drafts even within one millisecond or after clock rollback.
	lastMicros = Math.max(Date.now() * 1_000, lastMicros + 1);
	const clock = crypto.getRandomValues(new Uint16Array(1))[0] & 1023;
	let value = (BigInt(lastMicros) << 10n) | BigInt(clock);
	let tid = '';
	const alphabet = '234567abcdefghijklmnopqrstuvwxyz';

	for (let i = 0; i < 13; i += 1) {
		tid = alphabet.charAt(Number(value & 31n)) + tid;
		value >>= 5n;
	}

	return tid;
}
