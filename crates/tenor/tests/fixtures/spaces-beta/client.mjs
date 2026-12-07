import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { P256Keypair, Secp256k1Keypair } from '@atproto/crypto';
import {
	COMMIT_MAC_PROFILE,
	createDelegationToken,
	createSpaceSigHeaders,
	encapsulate,
	formatMacRequest,
	spaceHostAud,
	verifyRepoStarFull,
	verifySpaceToken
} from '@atproto/space';

const input = JSON.parse(readFileSync(0, 'utf8'));

async function drive() {
	switch (process.argv[2]) {
		case 'delegate': {
			const keypair = await Secp256k1Keypair.import(Buffer.from(input.memberKey, 'base64url'));

			return createDelegationToken({
				iss: input.member,
				sub: input.space,
				aud: spaceHostAud(input.authority),
				keypair
			});
		}

		case 'request': {
			const keypair = await P256Keypair.import(Buffer.from(input.holderKey, 'base64url'));

			const { payload } = await verifySpaceToken('credential', input.credential, {
				getSigningKey: () => input.signingKey,
				sub: input.space
			});

			assert.equal(payload.iss, input.authority);
			assert.equal(payload.cnf.kid, keypair.did());

			const { headers } = await createSpaceSigHeaders({
				authorization: `Atproto-Space-Credential ${input.credential}`,
				audience: input.authority,
				keypair
			});

			const { keyShare, sharedSecret } = await encapsulate(input.kemKey);
			headers['accept-signature'] = formatMacRequest(COMMIT_MAC_PROFILE, keyShare);

			return {
				headers: Object.entries(headers),
				keyShare,
				sharedSecret: Buffer.from(sharedSecret).toString('base64url')
			};
		}

		case 'verify': {
			const { records } = await verifyRepoStarFull([Buffer.from(input.archive, 'base64url')], {
				space: input.space,
				repo: input.repo,
				keyShare: input.keyShare,
				sharedSecret: Buffer.from(input.sharedSecret, 'base64url'),
				headers: new Headers(input.headers)
			});

			return records.map(({ collection, rkey }) => `${collection}/${rkey}`);
		}

		default:
			throw new Error('Expected delegate, request, or verify');
	}
}

process.stdout.write(JSON.stringify(await drive()));
