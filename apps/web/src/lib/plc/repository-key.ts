function legendreSymbol(value: bigint, modulus: bigint): bigint {
	let result = 1n;

	for (const bit of ((modulus - 1n) / 2n).toString(2)) {
		result = (result * result) % modulus;

		if (bit === '1') result = (result * value) % modulus;
	}

	return result;
}

// PLC signing keys use compressed secp256k1 or P-256 multicodec points.
/* oxlint-disable anti-slop/no-runtime-typeof, anti-slop/no-unknown-parameters */
export function isRepositoryKey(value: unknown): boolean {
	if (typeof value !== 'string' || !value.startsWith('did:key:z')) return false;

	const encoded = value.slice(9);

	if (encoded.length !== 48) return false;

	const alphabet = '123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz';
	let number = 0n;

	for (const character of encoded) {
		const digit = alphabet.indexOf(character);

		if (digit < 0) return false;

		number = number * 58n + BigInt(digit);
	}

	const hex = number.toString(16);

	if (hex.length !== 70) return false;

	const tag = hex.slice(0, 4);

	if (tag !== 'e701' && tag !== '8024') return false;

	const parity = hex.slice(4, 6);

	if (parity !== '02' && parity !== '03') return false;

	const secp = tag === 'e701';

	const p = secp
		? 0xfffffffffffffffffffffffffffffffffffffffffffffffffffffffefffffc2fn
		: 0xffffffff00000001000000000000000000000000ffffffffffffffffffffffffn;

	const a = secp ? 0n : p - 3n;
	const b = secp ? 7n : 0x5ac635d8aa3a93e7b3ebbd55769886bc651d06b0cc53b0f63bce3c3e27d2604bn;
	const x = BigInt(`0x${hex.slice(6)}`);

	if (x >= p) return false;

	const ySquared = (x * x * x + a * x + b) % p;

	return legendreSymbol(ySquared, p) === 1n;
}
/* oxlint-enable anti-slop/no-runtime-typeof, anti-slop/no-unknown-parameters */
