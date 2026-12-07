import { createHash } from 'node:crypto';
import { encode } from '@ipld/dag-cbor';
import { describe, expect, it, vi } from 'vitest';
import { didKey, generate, sign } from '../owner-key/index.js';
import { didOfSignedGenesis, signGenesis } from './index.js';

const handle = 'world.motet.test';
const tenor = 'https://tenor.motet.test';
const validSignature = Buffer.alloc(64, 7).toString('base64url');

/* oxlint-disable anti-slop/no-unsafe-dictionary-type */
function canonicalSigningBytes(value: Record<string, unknown>): string {
	return Buffer.from(encode(value)).toString('base64url');
}

// Independent RFC 4648 base32hex-lower -> PLC alphabet oracle using Node's SHA-256.
function referencePlcDid(operation: Record<string, unknown>): string {
	const digest = createHash('sha256').update(encode(operation)).digest();
	const alphabet = 'abcdefghijklmnopqrstuvwxyz234567';
	let bits = '';

	for (const byte of digest) bits += byte.toString(2).padStart(8, '0');
	let suffix = '';

	for (let offset = 0; offset < 120; offset += 5) {
		suffix += alphabet[Number.parseInt(bits.slice(offset, offset + 5), 2)];
	}

	return `did:plc:${suffix}`;
}
/* oxlint-enable anti-slop/no-unsafe-dictionary-type */

async function validOperation() {
	const owner = await generate();
	const ownerKey = await didKey(owner.publicKey);

	const operation = {
		type: 'plc_operation',
		prev: null,
		rotationKeys: [ownerKey],
		alsoKnownAs: [`at://${handle}`],
		verificationMethods: { atproto: ownerKey },
		services: { atproto_pds: { type: 'AtprotoPersonalDataServer', endpoint: tenor } }
	};

	return { owner, ownerKey, operation };
}

describe('PLC genesis validation and DID derivation', () => {
	// A divergence in CBOR hashing or 5-bit base32 slicing would derive a DID
	// different from the PLC directory's identifier for the signed genesis.
	it('matches the independent SHA-256 base32 oracle and Rust PLC fixture', async () => {
		const fixture = {
			sig: 'Z234aGNHJI47gYaVKtacOPnY46PMggQ-hkaMgW6GMlkXd3RCgH4sp8CJbkfjO1agIy8LK2Z0fHVzHzhWvAVwsA',
			prev: null,
			type: 'plc_operation',
			services: {
				atproto_pds: { type: 'AtprotoPersonalDataServer', endpoint: 'https://bsky.social' }
			},
			alsoKnownAs: ['at://ngerakines.bsky.social'],
			rotationKeys: [
				'did:key:zQ3shhCGUqDKjStzuDxPkTxN6ujddP4RkEKJJouJGRRkaLGbg',
				'did:key:zQ3shP5TBe1sQfSttXty15FAEHV1DZgcxRZNxvEWnPfLFwLxJ'
			],
			verificationMethods: { atproto: 'did:key:zQ3shP5TBe1sQfSttXty15FAEHV1DZgcxRZNxvEWnPfLFwLxJ' }
		};

		expect(await didOfSignedGenesis(fixture)).toBe('did:plc:cbkjy5n7bk3ax2wplmtjofq2');
		expect(await didOfSignedGenesis(fixture)).toBe(referencePlcDid(fixture));

		const { owner, ownerKey, operation } = await validOperation();

		// Add bytes covering 0xff/0xfe/0xfb so base64url '-' and '_' replacements are exercised.
		const signer = vi.fn(async (bytes: Uint8Array<ArrayBuffer>) => {
			expect(bytes).toEqual(encode(operation));

			return sign(owner.privateKey, bytes);
		});

		const result = await signGenesis(
			operation,
			canonicalSigningBytes(operation),
			ownerKey,
			handle,
			`${tenor}/`,
			signer
		);

		expect(signer).toHaveBeenCalledOnce();
		expect(result.did).toBe(referencePlcDid(result.signedOperation));
		expect(result.signedOperation).toEqual({ ...operation, sig: result.signedOperation.sig });
	});

	// Mutating the caller's object while awaiting WebCrypto must not alter the
	// signed operation returned to finishWorld, or sig would not match its fields.
	it('snapshots the canonical operation before awaiting the async signer', async () => {
		const { ownerKey, operation } = await validOperation();
		const bytes = canonicalSigningBytes(operation);

		const result = await signGenesis(operation, bytes, ownerKey, handle, tenor, async () => {
			operation.alsoKnownAs[0] = 'at://tampered.motet.test';

			return validSignature;
		});

		expect(result.signedOperation.alsoKnownAs).toEqual([`at://${handle}`]);
	});

	// Every field of an untrusted reservation must be validated with its exact
	// failure message before invoking the owner's private signing key.
	it('rejects malformed genesis envelopes, rotation keys, handles, signing keys and endpoints before signing', async () => {
		const { ownerKey, operation } = await validOperation();
		const otherKey = await didKey((await generate()).publicKey);
		const signer = vi.fn(async () => validSignature);

		for (const badEnvelope of [
			null,
			undefined,
			'plc_operation',
			[],
			{ ...operation, type: 'plc_tombstone' },
			{ ...operation, prev: 'bafyreiaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa' },
			{ ...operation, sig: undefined }
		]) {
			await expect(signGenesis(badEnvelope, 'AA', ownerKey, handle, tenor, signer)).rejects.toThrow(
				'Invalid PLC genesis'
			);
		}

		for (const badRotation of [
			{ ...operation, rotationKeys: 'not-an-array' },
			{ ...operation, rotationKeys: [] },
			{ ...operation, rotationKeys: [otherKey] },
			{ ...operation, rotationKeys: [ownerKey, otherKey] }
		]) {
			await expect(
				signGenesis(
					badRotation,
					canonicalSigningBytes(badRotation),
					ownerKey,
					handle,
					tenor,
					signer
				)
			).rejects.toThrow('Invalid PLC rotation keys');
		}

		for (const badHandle of [
			{ ...operation, alsoKnownAs: 'at://world.motet.test' },
			{ ...operation, alsoKnownAs: [] },
			{ ...operation, alsoKnownAs: [handle] },
			{ ...operation, alsoKnownAs: [`at://${handle}`, 'at://extra.motet.test'] }
		]) {
			await expect(
				signGenesis(badHandle, canonicalSigningBytes(badHandle), ownerKey, handle, tenor, signer)
			).rejects.toThrow('Invalid PLC handle');
		}

		for (const badVerification of [
			{ ...operation, verificationMethods: null },
			{ ...operation, verificationMethods: [] },
			{ ...operation, verificationMethods: 'not-a-map' },
			{ ...operation, verificationMethods: {} },
			{ ...operation, verificationMethods: { atproto: 'did:key:zInvalid' } }
		]) {
			await expect(
				signGenesis(
					badVerification,
					canonicalSigningBytes(badVerification),
					ownerKey,
					handle,
					tenor,
					signer
				)
			).rejects.toThrow('Invalid PLC signing key');
		}

		for (const badServices of [
			{ ...operation, services: null },
			{ ...operation, services: [] },
			{ ...operation, services: 'not-a-map' },
			{ ...operation, services: { atproto_pds: null } },
			{ ...operation, services: { atproto_pds: [] } },
			{ ...operation, services: { atproto_pds: 'not-a-map' } },
			{
				...operation,
				services: { atproto_pds: { type: 'OtherService', endpoint: tenor } }
			},
			{
				...operation,
				services: { atproto_pds: { type: 'AtprotoPersonalDataServer', endpoint: 123 } }
			},
			{
				...operation,
				services: { atproto_pds: { type: 'AtprotoPersonalDataServer', endpoint: [tenor] } }
			},
			{
				...operation,
				services: { atproto_pds: { type: 'AtprotoPersonalDataServer', endpoint: 'not a url' } }
			},
			{
				...operation,
				services: {
					atproto_pds: { type: 'AtprotoPersonalDataServer', endpoint: 'https://evil.example' }
				}
			},
			{
				...operation,
				services: {
					atproto_pds: { type: 'AtprotoPersonalDataServer', endpoint: `${tenor}/subpath` }
				}
			}
		]) {
			await expect(
				signGenesis(
					badServices,
					canonicalSigningBytes(badServices),
					ownerKey,
					handle,
					tenor,
					signer
				)
			).rejects.toThrow('Invalid PLC PDS endpoint');
		}

		await expect(
			signGenesis(
				operation,
				canonicalSigningBytes(operation),
				ownerKey,
				handle,
				'not a url',
				signer
			)
		).rejects.toThrow('Invalid PLC PDS endpoint');

		expect(signer).not.toHaveBeenCalled();
	});

	// Non-canonical base64url, mismatched signingBytes or wrong-width signatures
	// could cause the owner to sign different bytes or submit an invalid signature.
	it('enforces canonical unpadded base64url on signingBytes and 64-byte signatures', async () => {
		const { ownerKey, operation } = await validOperation();
		const canonical = encode(operation);
		const validEncoded = Buffer.from(canonical).toString('base64url');
		const signer = vi.fn(async () => validSignature);

		for (const malformed of [
			'',
			'A',
			'ABCDE',
			`${validEncoded}=`,
			`${validEncoded}+`,
			`${validEncoded}/`,
			`  ${validEncoded}`,
			`${validEncoded}  `,
			// Non-zero trailing padding bits decode to the same bytes in atob but are non-canonical.
			'AB'
		]) {
			const expectedError = malformed === 'AB' ? 'Noncanonical base64url' : 'Invalid base64url';
			await expect(
				signGenesis(operation, malformed, ownerKey, handle, tenor, signer)
			).rejects.toThrow(expectedError);
		}

		const shorter = Buffer.from(canonical.subarray(0, canonical.length - 1)).toString('base64url');
		const longer = Buffer.concat([Buffer.from(canonical), Buffer.from([0])]).toString('base64url');
		const altered = Buffer.from(canonical);
		altered[altered.length - 1] ^= 1;

		for (const mismatched of [shorter, longer, Buffer.from(altered).toString('base64url')]) {
			await expect(
				signGenesis(operation, mismatched, ownerKey, handle, tenor, signer)
			).rejects.toThrow('PLC signing bytes do not match operation');
		}

		expect(signer).not.toHaveBeenCalled();

		// Exercise '-' (62) and '_' (63) in canonical base64url round-trip and signature width check.
		const dashUnderscoreSig = Buffer.alloc(64, 0xfb);
		dashUnderscoreSig[0] = 0xff;
		const encodedSig = dashUnderscoreSig.toString('base64url');
		expect(encodedSig).toContain('-');
		expect(encodedSig).toContain('_');

		const accepted = await signGenesis(
			operation,
			validEncoded,
			ownerKey,
			handle,
			`${tenor}/`,
			async () => encodedSig
		);

		expect(accepted.signedOperation.sig).toBe(encodedSig);

		for (const badSig of [
			Buffer.alloc(63, 1).toString('base64url'),
			Buffer.alloc(65, 1).toString('base64url')
		]) {
			await expect(
				signGenesis(operation, validEncoded, ownerKey, handle, tenor, async () => badSig)
			).rejects.toThrow('Invalid PLC signature');
		}
	});
});
