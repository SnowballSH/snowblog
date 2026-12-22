import { type ChildProcess, spawn } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import { once } from 'node:events';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { startFixtureAdminApi } from './fixture-admin-api.ts';

type Env = Record<string, string | undefined>;

const PORT = Number(process.env.SMOKE_PORT ?? 4174);
const METRICS_PORT = 9464;
const ORIGIN = `http://127.0.0.1:${PORT}`;
const REFUSED_START_TIMEOUT_MS = 5000;

const PROXY_SECRET_HEADER = 'X-Snowblog-Admin-Proxy-Secret';
const IDENTITY_HEADER = 'Remote-User';
const SIGN_IN_REQUIRED = 'sign in through the proxy';
const SHORT_SECRET_MARKER = 'smoke-short-secret-marker';

const secretsDir = mkdtempSync(join(tmpdir(), 'snowblog-admin-smoke-'));
const tokenFile = join(secretsDir, 'token');
writeFileSync(tokenFile, 'smoke-token\n', { mode: 0o600 });
const proxySecret = randomBytes(32).toString('hex');
const proxySecretFile = join(secretsDir, 'proxy-secret');
writeFileSync(proxySecretFile, `${proxySecret}\n`, { mode: 0o600 });
const shortSecretFile = join(secretsDir, 'short-proxy-secret');
writeFileSync(shortSecretFile, `${SHORT_SECRET_MARKER}\n`, { mode: 0o600 });

const forged = { [IDENTITY_HEADER]: 'smoke' };
const wrongSecret = { [PROXY_SECRET_HEADER]: '0'.repeat(64), [IDENTITY_HEADER]: 'smoke' };
const secretOnly = { [PROXY_SECRET_HEADER]: proxySecret };
const otherUser = { [PROXY_SECRET_HEADER]: proxySecret, [IDENTITY_HEADER]: 'other' };
const signedIn = { [PROXY_SECRET_HEADER]: proxySecret, [IDENTITY_HEADER]: 'smoke' };

const api = startFixtureAdminApi();

const baseEnv: Env = {
	...process.env,
	NODE_ENV: 'production',
	PORT: String(PORT),
	ORIGIN,
	SNOWBLOG_API_URL: `http://127.0.0.1:${api.port}`,
	SNOWBLOG_ADMIN_TOKEN_FILE: tokenFile,
	ADMIN_PROXY_SECRET_FILE: proxySecretFile,
	ADMIN_ALLOWED_USERS: 'smoke',
	SNOWBLOG_ADMIN_METRICS_LISTEN: `127.0.0.1:${METRICS_PORT}`
};

const server = spawn(process.execPath, ['./build'], { env: baseEnv, stdio: 'inherit' });

let cleanedUp = false;
function cleanup(): void {
	if (cleanedUp) return;
	cleanedUp = true;
	server.kill();
	api.stop();
	rmSync(secretsDir, { recursive: true, force: true });
}

process.once('exit', cleanup);

function shutdown(code: number): never {
	cleanup();
	process.exit(code);
}

async function stop(child: ChildProcess): Promise<void> {
	if (child.exitCode !== null || child.signalCode !== null) return;
	const exited = once(child, 'exit');
	child.kill('SIGKILL');
	await exited;
}

async function waitUntilReady(): Promise<void> {
	for (let attempt = 0; attempt < 50; attempt += 1) {
		try {
			const response = await fetch(`${ORIGIN}/blogs/healthz`, { redirect: 'manual' });
			if (response.status > 0) return;
		} catch {
			await new Promise((resolve) => setTimeout(resolve, 200));
		}
	}
	console.error('server never became ready');
	shutdown(1);
}

let failures = 0;
const bodies: string[] = [];

function report(ok: boolean, line: string): void {
	console.log(`${ok ? 'ok  ' : 'FAIL'} ${line}`);
	if (!ok) failures += 1;
}

async function check(
	label: string,
	path: string,
	status: number,
	contains: string,
	headers?: Record<string, string>
): Promise<string> {
	const response = await fetch(`${ORIGIN}${path}`, { headers });
	const body = await response.text();
	bodies.push(body);
	report(
		response.status === status && body.includes(contains),
		`${label} [${response.status}] ~ ${contains}`
	);
	return body;
}

function envWithout(key: string): Env {
	const env = { ...baseEnv };
	delete env[key];
	return env;
}

// A start that is refused must exit on its own, non-zero, naming the variable at fault, and print
// nothing from mustNotContain. Output is never echoed, so a leaked value cannot reach the log.
async function expectRefusedStart(
	label: string,
	env: Env,
	mustName: string,
	mustNotContain: readonly string[]
): Promise<void> {
	const child = spawn(process.execPath, ['./build'], {
		env: { ...env, PORT: String(PORT + 2) },
		stdio: ['ignore', 'pipe', 'pipe']
	});
	let output = '';
	const collect = (chunk: Buffer) => {
		output += chunk.toString();
	};
	child.stdout.on('data', collect);
	child.stderr.on('data', collect);
	let timedOut = false;
	const timer = setTimeout(() => {
		timedOut = true;
		child.kill('SIGKILL');
	}, REFUSED_START_TIMEOUT_MS);
	const [code] = await once(child, 'exit');
	clearTimeout(timer);
	const names = output.includes(mustName);
	const leaked = mustNotContain.filter((text) => output.includes(text)).length;
	const outcome = timedOut ? 'did not exit on its own' : `exit ${code}`;
	report(
		!timedOut && code !== 0 && names && leaked === 0,
		`${label} exits non-zero naming ${mustName} [${outcome}; named: ${names}; forbidden strings: ${leaked}]`
	);
}

await waitUntilReady();

await check('GET /blogs/healthz', '/blogs/healthz', 200, '"status":"ok"');

const fixtureCallsBeforeRefusals = api.requests().length;
await check('GET /blogs/ (forged Remote-User only)', '/blogs/', 401, SIGN_IN_REQUIRED, forged);
await check('GET /blogs/ (wrong secret)', '/blogs/', 401, SIGN_IN_REQUIRED, wrongSecret);
await check('GET /blogs/ (no headers)', '/blogs/', 401, SIGN_IN_REQUIRED);
await check('GET /blogs/ (secret, no Remote-User)', '/blogs/', 401, SIGN_IN_REQUIRED, secretOnly);
await check('GET /blogs/ (secret, Remote-User: other)', '/blogs/', 403, 'forbidden', otherUser);
const adminCallsDuringRefusals = api.requests().length - fixtureCallsBeforeRefusals;

const signedInPage = await check(
	'GET /blogs/ (secret, Remote-User: smoke)',
	'/blogs/',
	200,
	'snowblog admin',
	signedIn
);
await check(
	'GET /blogs/posts/smoke-post/write/en (secret, Remote-User: smoke)',
	'/blogs/posts/smoke-post/write/en',
	200,
	'write · smoke-post/en',
	signedIn
);

report(
	adminCallsDuringRefusals === 0,
	`refused requests made no admin API call [${adminCallsDuringRefusals}]`
);
report(
	api.requests().every((request) => !request.hasProxySecret && !request.hasIdentity),
	'no admin API call carried the proxy secret or the identity header'
);
report(
	bodies.every((body) => !body.includes(proxySecret)),
	'no response body contains the proxy secret'
);

const clientAsset = signedInPage.match(/\/blogs\/_app\/immutable\/[^"'\s]+/)?.[0];
if (clientAsset === undefined) {
	report(false, 'the signed-in page links a client asset under /blogs/_app/immutable/');
} else {
	await check(`GET ${clientAsset} (no headers)`, clientAsset, 200, '');
}

{
	const response = await fetch(`http://127.0.0.1:${METRICS_PORT}/metrics`);
	const body = await response.text();
	const ok = response.status === 200 && body.includes('snowblog_admin_');
	console.log(
		`${ok ? 'ok  ' : 'FAIL'} GET :${METRICS_PORT}/metrics [${response.status}] ~ snowblog_admin_`
	);
	if (!ok) failures += 1;
}

await stop(server);

await expectRefusedStart(
	'server without ADMIN_ALLOWED_USERS',
	envWithout('ADMIN_ALLOWED_USERS'),
	'ADMIN_ALLOWED_USERS',
	[proxySecret]
);
await expectRefusedStart(
	'server without ADMIN_PROXY_SECRET_FILE',
	envWithout('ADMIN_PROXY_SECRET_FILE'),
	'ADMIN_PROXY_SECRET_FILE',
	[
		'SNOWBLOG_API_URL',
		'SNOWBLOG_ADMIN_TOKEN_FILE',
		'ADMIN_ALLOWED_USERS',
		'ORIGIN',
		'SNOWBLOG_ADMIN_METRICS_LISTEN'
	]
);
await expectRefusedStart(
	'server with a proxy secret shorter than 32 characters',
	{ ...baseEnv, ADMIN_PROXY_SECRET_FILE: shortSecretFile },
	'ADMIN_PROXY_SECRET_FILE',
	[SHORT_SECRET_MARKER]
);

shutdown(failures === 0 ? 0 : 1);
