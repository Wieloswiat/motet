import { spawnSync } from 'node:child_process';
import { lookup } from 'node:dns/promises';
import { readFileSync, statSync } from 'node:fs';
import { dirname, isAbsolute, resolve } from 'node:path';

const env = process.env;
const curl = process.argv[2] ?? '';
const loopback = new Set(['127.0.0.1', '::1', '[::1]']);

class FixtureError extends Error {}

type ArchiveConfig = {
	endpoint?: string;
	bucket?: string;
	region?: string;
	accessKeyId?: string;
	secretAccessKey?: string;
	masterKeyFile?: string;
	namespaceFile?: string;
	allowHttp?: boolean;
};

function requireFixture(ok: boolean | string | undefined, message: string): asserts ok {
	if (!ok) throw new FixtureError(message);
}

function privateFile(path: string, name: string, size?: number): void {
	const stat = statSync(path, { throwIfNoEntry: false });
	requireFixture(
		stat?.isFile() && (stat.mode & 0o077) === 0 && (size === undefined || stat.size === size),
		name
	);
}

function matches(value: string | undefined, pattern: RegExp): value is string {
	return value !== undefined && pattern.exec(String(value))?.[0] === value;
}

function listBucket(
	endpoint: URL,
	bucket: string,
	region: string,
	key?: string,
	secret?: string
): string {
	const credential = /^[A-Za-z0-9._+/=-]+$/;
	requireFixture(
		matches(key, credential) && matches(secret, credential),
		'Require explicit S3 credentials for all three principals.'
	);

	const result = spawnSync(
		curl,
		[
			'--disable',
			'--config',
			'-',
			'--noproxy',
			'*',
			'--aws-sigv4',
			`aws:amz:${region}:s3`,
			'--max-time',
			'5',
			'--silent',
			'--output',
			'/dev/null',
			'--write-out',
			'%{http_code}',
			`${endpoint.origin}/${bucket}?list-type=2&max-keys=1`
		],
		{ input: `user = "${key}:${secret}"\n`, encoding: 'utf8' }
	);

	requireFixture(
		result.status === 0 && !result.error,
		'Protected S3 did not answer the signed preflight.'
	);

	return result.stdout;
}

async function check() {
	requireFixture(
		env.MOTET_APPVIEW_PUBLIC_ORIGIN === 'https://motet.test' &&
			env.MOTET_APPVIEW_DEFAULT_PDS === 'https://pds.motet.test' &&
			env.MOTET_TENOR_PUBLIC_URL === 'https://tenor.motet.test',
		'Only the local .test service origins are allowed.'
	);

	if (env.MOTET_TEST_WORLD_CONVERSION === 'true') {
		const credential = env.MOTET_WORLD_CONVERSION_KEY_FILE;
		requireFixture(
			credential && isAbsolute(credential),
			'Set the local World conversion key path.'
		);
		privateFile(credential, 'The World conversion key must be 32 raw bytes and private.', 32);
	}

	const path = env.MOTET_APPVIEW_PRIVATE_ARCHIVE_CONFIG;

	requireFixture(
		path && isAbsolute(path),
		'Set MOTET_APPVIEW_PRIVATE_ARCHIVE_CONFIG to the absolute path used by the local AppView.'
	);
	privateFile(path, 'Protected archive config must be a private readable file.');

	for (const host of ['motet.test', 'pds.motet.test', 'tenor.motet.test']) {
		const addresses = await lookup(host, { all: true }).catch(() => []);
		requireFixture(
			addresses.length > 0 && addresses.every(({ address }) => loopback.has(address)),
			`${host} must resolve only to loopback.`
		);
	}

	let config: ArchiveConfig;
	let endpoint: URL;

	try {
		config = JSON.parse(readFileSync(path, 'utf8'));
		endpoint = new URL(config.endpoint ?? '');
	} catch {
		throw new FixtureError('Could not read the protected archive configuration.');
	}

	requireFixture(
		loopback.has(endpoint.hostname) &&
			!endpoint.username &&
			!endpoint.password &&
			endpoint.pathname === '/' &&
			!endpoint.search &&
			!endpoint.hash &&
			(endpoint.protocol === 'https:' ||
				(endpoint.protocol === 'http:' && config.allowHttp === true)),
		'Protected S3 must be a pathless loopback endpoint.'
	);
	requireFixture(
		matches(config.bucket, /^[a-z0-9][a-z0-9.-]{1,61}[a-z0-9]$/) &&
			config.bucket !== env.MOTET_APPVIEW_S3_BUCKET &&
			config.bucket !== env.MOTET_TENOR_S3_BUCKET &&
			matches(config.region, /^[a-z0-9-]+$/),
		'Set an independent protected bucket and region.'
	);
	requireFixture(
		matches(config.masterKeyFile, /^[^\0]+$/) && matches(config.namespaceFile, /^[^\0]+$/),
		'Set both protected archive key files.'
	);
	privateFile(
		resolve(dirname(path), config.masterKeyFile),
		'Protected archive master key must be 32 raw bytes and private.',
		32
	);
	privateFile(
		resolve(dirname(path), config.namespaceFile),
		'Protected archive namespace key must be 32 raw bytes and private.',
		32
	);
	requireFixture(
		listBucket(
			endpoint,
			config.bucket,
			config.region,
			config.accessKeyId,
			config.secretAccessKey
		) === '200',
		'Protected S3 bucket is missing or refuses its own principal.'
	);
	requireFixture(
		listBucket(
			endpoint,
			config.bucket,
			config.region,
			env.MOTET_APPVIEW_S3_ACCESS_KEY,
			env.MOTET_APPVIEW_S3_SECRET_KEY
		) === '403' &&
			listBucket(
				endpoint,
				config.bucket,
				config.region,
				env.MOTET_TENOR_S3_ACCESS_KEY,
				env.MOTET_TENOR_S3_SECRET_KEY
			) === '403',
		'Protected S3 must refuse the ordinary archive and tenor principals.'
	);
	console.log('Members-play preflight: local origins and protected bucket verified.');
}

await check().catch((error) => {
	// Filesystem and connectivity exceptions can include a private path or endpoint.
	const message =
		error instanceof FixtureError ? error.message : 'Cannot validate the isolated local stack.';

	console.error(`Members-play preflight: ${message}`);
	process.exitCode = 1;
});
