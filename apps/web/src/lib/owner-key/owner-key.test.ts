import { describe, expect, it, vi } from 'vitest';
import { p256 } from '@noble/curves/p256';
import { isRepositoryKey } from '../plc/repository-key.js';
import { BackupError, didKey, exportBackup, generate, sign, verifyBackup } from './index.js';

const p256Order = 0xffffffff00000000ffffffffffffffffbce6faada7179e84f3b9cac2fc632551n;

const worldDid = 'did:plc:abcdefghijklmnopqrstuvwx';
const passphrase = 'owner-recovery-passphrase';

function decodeBase64url(value: string): Uint8Array {
	return Buffer.from(value, 'base64url');
}

function encodeBase64url(bytes: Uint8Array): string {
	return Buffer.from(bytes).toString('base64url');
}

describe('owner rotation key and encrypted backup boundaries', () => {
	// Generated keys must be extractable P-256 ECDSA keys whose compressed
	// multicodec did:key verifies low-S signatures across arbitrary messages.
	it('generates extractable P-256 keys, encodes valid did:keys and normalizes signatures to low-S', async () => {
		const pair = await generate();
		expect(pair.privateKey.extractable).toBe(true);
		expect(pair.privateKey.usages).toEqual(['sign']);
		expect(pair.publicKey.usages).toEqual(['verify']);

		const encodedDid = await didKey(pair.publicKey);
		expect(isRepositoryKey(encodedDid)).toBe(true);

		// Exercise both even and odd Y parities so 2 | (y[64] & 1) cannot hardcode 2 or 3.
		const parities = new Set<number>();

		for (let attempt = 0; attempt < 32 && parities.size < 2; attempt++) {
			const candidate = attempt === 0 ? pair : await generate();
			const candidateDid = await didKey(candidate.publicKey);
			expect(isRepositoryKey(candidateDid)).toBe(true);
			const raw = new Uint8Array(await crypto.subtle.exportKey('raw', candidate.publicKey));
			parities.add(raw[64] & 1);
		}

		expect(parities.size).toBe(2);

		// Reject non-P-256 public keys and 65-byte keys without the SEC1 0x04 uncompressed prefix.
		const p384 = await crypto.subtle.generateKey({ name: 'ECDSA', namedCurve: 'P-384' }, true, [
			'sign',
			'verify'
		]);

		await expect(didKey(p384.publicKey)).rejects.toThrow('Expected a P-256 public key');

		const raw65NonPoint = await crypto.subtle.importKey(
			'raw',
			new Uint8Array(65),
			{ name: 'HMAC', hash: 'SHA-256' },
			true,
			['sign']
		);

		await expect(didKey(raw65NonPoint)).rejects.toThrow('Expected a P-256 public key');

		// 32 samples give < 2^-31 chance of missing WebCrypto's high-S half of the curve order.
		const rawPublic = new Uint8Array(await crypto.subtle.exportKey('raw', pair.publicKey));
		const compressed = new Uint8Array(33);
		compressed[0] = 2 | (rawPublic[64] & 1);
		compressed.set(rawPublic.subarray(1, 33), 1);

		for (let i = 0; i < 48; i++) {
			const msg = new Uint8Array([i, i ^ 0xa5, 255 - i]);
			const sig = decodeBase64url(await sign(pair.privateKey, msg));
			const digest = new Uint8Array(await crypto.subtle.digest('SHA-256', msg));
			expect(sig).toHaveLength(64);
			expect(p256.verify(sig, digest, compressed, { lowS: true })).toBe(true);
		}

		await expect(sign(p384.privateKey, new Uint8Array([1, 2, 3]))).rejects.toThrow(
			'Expected a compact P-256 signature'
		);

		// Exact half-order boundary: s = floor(n / 2) is already low-S and must not flip,
		// while s = floor(n / 2) + 1 is high-S and must normalize to floor(n / 2).
		const halfOrder = p256Order >> 1n;
		const halfOrderHex = halfOrder.toString(16).padStart(64, '0');
		const overHalfHex = (halfOrder + 1n).toString(16).padStart(64, '0');
		const rHex = '01'.repeat(32);
		const subtleSign = vi.spyOn(crypto.subtle, 'sign');

		try {
			subtleSign.mockResolvedValueOnce(
				new Uint8Array(Buffer.from(`${rHex}${halfOrderHex}`, 'hex')).buffer
			);

			const atHalf = decodeBase64url(await sign(pair.privateKey, new Uint8Array([9])));
			expect(Buffer.from(atHalf.subarray(32)).toString('hex')).toBe(halfOrderHex);

			subtleSign.mockResolvedValueOnce(
				new Uint8Array(Buffer.from(`${rHex}${overHalfHex}`, 'hex')).buffer
			);

			const overHalf = decodeBase64url(await sign(pair.privateKey, new Uint8Array([9])));
			expect(Buffer.from(overHalf.subarray(32)).toString('hex')).toBe(halfOrderHex);
		} finally {
			subtleSign.mockRestore();
		}
	});

	// Iteration bounds protect against zero-work exports and CPU-exhaustion imports;
	// BackupError codes distinguish invalid files from wrong passphrases or mismatched identities.
	it('enforces PBKDF2 iteration bounds, BackupError messages and full envelope validation', async () => {
		expect(new BackupError('invalid-file')).toMatchObject({
			name: 'BackupError',
			code: 'invalid-file',
			message: 'invalid-file'
		});
		expect(new BackupError('authentication-failed')).toMatchObject({
			name: 'BackupError',
			code: 'authentication-failed',
			message: 'Wrong passphrase or damaged backup'
		});

		const key = await generate();
		const keyDid = await didKey(key.publicKey);
		const expected = { worldDid, didKey: keyDid };

		for (const badIterations of [0, -1, 1.5, Number.NaN, 10_000_001]) {
			await expect(
				exportBackup({ key, worldDid, passphrase, iterations: badIterations })
			).rejects.toThrow('Invalid PBKDF2 iteration count');
		}

		// Boundary iteration counts 1 and default 600_000 both round-trip and bind AAD.
		const defaultExport = JSON.parse(await exportBackup({ key, worldDid, passphrase }));
		expect(defaultExport.kdf.iterations).toBe(600_000);
		expect(defaultExport.instructions).toContain('Losing both copies of the key');

		const fastFile = await exportBackup({ key, worldDid, passphrase, iterations: 1 });
		const parsed = JSON.parse(fastFile);
		const restored = await verifyBackup(fastFile, passphrase, expected);
		expect(await didKey(restored.publicKey)).toBe(keyDid);
		expect(restored.privateKey.extractable).toBe(true);
		expect(restored.publicKey.extractable).toBe(true);

		for (const invalidRaw of ['{not-json', 'null', '[]', '"text"', '42']) {
			await expect(verifyBackup(invalidRaw, passphrase, expected)).rejects.toMatchObject({
				code: 'invalid-file'
			});
		}

		for (const mutatedEnvelope of [
			{ ...parsed, format: 'other.format' },
			{ ...parsed, version: 2 },
			{ ...parsed, worldDid: 123 },
			{ ...parsed, didKey: null },
			{ ...parsed, kdf: null },
			{ ...parsed, kdf: [] },
			{ ...parsed, kdf: 'PBKDF2' },
			{ ...parsed, kdf: { ...parsed.kdf, name: 'PBKDF2-SHA-512' } },
			{ ...parsed, kdf: { ...parsed.kdf, iterations: '1' } },
			{ ...parsed, kdf: { ...parsed.kdf, iterations: 1.5 } },
			{ ...parsed, kdf: { ...parsed.kdf, iterations: 0 } },
			{ ...parsed, kdf: { ...parsed.kdf, iterations: 10_000_001 } },
			{ ...parsed, kdf: { ...parsed.kdf, salt: 123 } },
			{ ...parsed, kdf: { ...parsed.kdf, salt: 'A' } },
			{
				...parsed,
				kdf: { ...parsed.kdf, salt: Buffer.alloc(16, 0xfb).toString('base64') }
			},
			{
				...parsed,
				kdf: { ...parsed.kdf, salt: Buffer.alloc(16, 0xff).toString('base64').slice(0, 22) }
			},
			{ ...parsed, kdf: { ...parsed.kdf, salt: `  ${parsed.kdf.salt}` } },
			{ ...parsed, kdf: { ...parsed.kdf, salt: `${parsed.kdf.salt}  ` } },
			{ ...parsed, kdf: { ...parsed.kdf, salt: encodeBase64url(new Uint8Array(15)) } },
			{ ...parsed, kdf: { ...parsed.kdf, salt: encodeBase64url(new Uint8Array(17)) } },
			{ ...parsed, cipher: null },
			{ ...parsed, cipher: [] },
			{ ...parsed, cipher: 'AES' },
			{ ...parsed, cipher: { ...parsed.cipher, name: 'AES-128-GCM' } },
			{ ...parsed, cipher: { ...parsed.cipher, iv: 123 } },
			{ ...parsed, cipher: { ...parsed.cipher, iv: encodeBase64url(new Uint8Array(11)) } },
			{ ...parsed, cipher: { ...parsed.cipher, iv: encodeBase64url(new Uint8Array(13)) } },
			{ ...parsed, cipher: { ...parsed.cipher, ciphertext: null } },
			{ ...parsed, cipher: { ...parsed.cipher, ciphertext: encodeBase64url(new Uint8Array(15)) } }
		]) {
			await expect(
				verifyBackup(JSON.stringify(mutatedEnvelope), passphrase, expected)
			).rejects.toMatchObject({ code: 'invalid-file' });
		}

		// Minimum 16-byte AES-GCM tag length reaches decryption and fails authentication, not invalid-file.
		await expect(
			verifyBackup(
				JSON.stringify({
					...parsed,
					cipher: { ...parsed.cipher, ciphertext: encodeBase64url(new Uint8Array(16)) }
				}),
				passphrase,
				expected
			)
		).rejects.toMatchObject({ code: 'authentication-failed' });

		await expect(
			verifyBackup(fastFile, passphrase, { ...expected, worldDid: 'did:plc:differentworld000000' })
		).rejects.toMatchObject({ code: 'world-mismatch' });

		await expect(
			verifyBackup(fastFile, passphrase, { ...expected, didKey: `${keyDid}x` })
		).rejects.toMatchObject({ code: 'key-mismatch' });

		await expect(verifyBackup(fastFile, 'wrong-passphrase', expected)).rejects.toMatchObject({
			code: 'authentication-failed'
		});
	});

	// An encrypted payload whose decrypted JWK is malformed or mismatches the
	// outer didKey or private scalar must be rejected even with a valid AES-GCM tag.
	it('rejects valid AES-GCM ciphertexts that decrypt to malformed or mismatched JWK material', async () => {
		const key = await generate();
		const other = await generate();
		const keyDid = await didKey(key.publicKey);
		const expected = { worldDid, didKey: keyDid };
		const realJwk = await crypto.subtle.exportKey('jwk', key.privateKey);
		const otherJwk = await crypto.subtle.exportKey('jwk', other.privateKey);

		async function forgeEncryptedPayload(plaintextBytes: Uint8Array<ArrayBuffer>): Promise<string> {
			const salt = new Uint8Array(16);
			const iv = new Uint8Array(12);

			const material = await crypto.subtle.importKey(
				'raw',
				new TextEncoder().encode(passphrase),
				'PBKDF2',
				false,
				['deriveKey']
			);

			const aesKey = await crypto.subtle.deriveKey(
				{ name: 'PBKDF2', hash: 'SHA-256', salt, iterations: 1 },
				material,
				{ name: 'AES-GCM', length: 256 },
				false,
				['encrypt']
			);

			const aad = new TextEncoder().encode(
				JSON.stringify(['at.motet.owner-key.backup', 1, worldDid, keyDid])
			);

			const encrypted = await crypto.subtle.encrypt(
				{ name: 'AES-GCM', iv, additionalData: aad },
				aesKey,
				plaintextBytes
			);

			return JSON.stringify({
				format: 'at.motet.owner-key.backup',
				version: 1,
				worldDid,
				didKey: keyDid,
				kdf: { name: 'PBKDF2-SHA-256', iterations: 1, salt: encodeBase64url(salt) },
				cipher: {
					name: 'AES-256-GCM',
					iv: encodeBase64url(iv),
					ciphertext: encodeBase64url(new Uint8Array(encrypted))
				}
			});
		}

		// Invalid UTF-8 bytes inside an otherwise-valid JSON JWK must fail fatal UTF-8 decoding
		// rather than replacing 0xff with U+FFFD and importing the key.
		const jwkPrefix = new TextEncoder().encode(
			`{"kty":"EC","crv":"P-256","x":"${realJwk.x}","y":"${realJwk.y}","d":"${realJwk.d}","note":"`
		);

		const jwkSuffix = new TextEncoder().encode('"}');
		const nonUtf8ValidJsonJwk = new Uint8Array(jwkPrefix.length + 1 + jwkSuffix.length);
		nonUtf8ValidJsonJwk.set(jwkPrefix, 0);
		nonUtf8ValidJsonJwk[jwkPrefix.length] = 0xff;
		nonUtf8ValidJsonJwk.set(jwkSuffix, jwkPrefix.length + 1);

		await expect(
			verifyBackup(await forgeEncryptedPayload(nonUtf8ValidJsonJwk), passphrase, expected)
		).rejects.toMatchObject({ code: 'invalid-file' });

		for (const badJwk of [
			null,
			[],
			'jwk',
			{ ...realJwk, kty: 'RSA' },
			{ ...realJwk, crv: 'P-384' },
			{ ...realJwk, x: [realJwk.x] },
			{ ...realJwk, y: [realJwk.y] },
			{ ...realJwk, d: [realJwk.d] },
			{ ...realJwk, x: 'not-a-coordinate' }
		]) {
			const bytes = new TextEncoder().encode(JSON.stringify(badJwk));
			await expect(
				verifyBackup(await forgeEncryptedPayload(bytes), passphrase, expected)
			).rejects.toMatchObject({ code: 'invalid-file' });
		}

		// Public coordinates for another key must fail with key-mismatch.
		const wrongPublic = new TextEncoder().encode(JSON.stringify(otherJwk));
		await expect(
			verifyBackup(await forgeEncryptedPayload(wrongPublic), passphrase, expected)
		).rejects.toMatchObject({ code: 'key-mismatch' });

		// Even on a WebCrypto backend whose importKey does not validate d * G == (x, y),
		// the challenge signature check must reject a mismatched private key with key-mismatch.
		const validEncrypted = await forgeEncryptedPayload(
			new TextEncoder().encode(JSON.stringify(realJwk))
		);

		const pbkdf2Material = await crypto.subtle.importKey(
			'raw',
			new TextEncoder().encode(passphrase),
			'PBKDF2',
			false,
			['deriveKey']
		);

		const importSpy = vi.spyOn(crypto.subtle, 'importKey');

		try {
			importSpy
				.mockResolvedValueOnce(pbkdf2Material)
				.mockResolvedValueOnce(other.privateKey)
				.mockResolvedValueOnce(key.publicKey);

			await expect(verifyBackup(validEncrypted, passphrase, expected)).rejects.toMatchObject({
				code: 'key-mismatch'
			});
		} finally {
			importSpy.mockRestore();
		}
	});

	// Accepting 10,000,000 iterations (the inclusive ceiling) in both export and
	// import prevents off-by-one rejection of maximum-strength backups.
	// These two cases run the full KDF, not the usual 600,000 iterations.
	const ceilingBudget = { timeout: 30_000 };
	it(
		'accepts the inclusive 10,000,000 PBKDF2 iteration ceiling in exportBackup',
		ceilingBudget,
		async () => {
			const key = await generate();

			const exported = JSON.parse(
				await exportBackup({ key, worldDid, passphrase, iterations: 10_000_000 })
			);

			expect(exported.kdf.iterations).toBe(10_000_000);
		}
	);

	it(
		'accepts the inclusive 10,000,000 PBKDF2 iteration ceiling in verifyBackup',
		ceilingBudget,
		async () => {
			const key = await generate();
			const keyDid = await didKey(key.publicKey);

			const ceilingEnvelope = JSON.stringify({
				format: 'at.motet.owner-key.backup',
				version: 1,
				worldDid,
				didKey: keyDid,
				kdf: {
					name: 'PBKDF2-SHA-256',
					iterations: 10_000_000,
					salt: encodeBase64url(new Uint8Array(16))
				},
				cipher: {
					name: 'AES-256-GCM',
					iv: encodeBase64url(new Uint8Array(12)),
					ciphertext: encodeBase64url(new Uint8Array(16))
				}
			});

			await expect(
				verifyBackup(ceilingEnvelope, passphrase, { worldDid, didKey: keyDid })
			).rejects.toMatchObject({ code: 'authentication-failed' });
		}
	);
});
