import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { initConfig, loadConfig } from '#lib/server/config.js';
import { PROXY_SECRET_HEADER } from '#lib/server/identity.js';

vi.mock('$app/env', () => ({ building: false, dev: false }));
vi.mock('$app/paths', () => ({ resolve: () => '/blogs/' }));
vi.mock('#lib/server/metrics.js', async (importOriginal) => ({
	...(await importOriginal<typeof import('#lib/server/metrics.js')>()),
	startMetricsServer: vi.fn()
}));

const SECRET = 'hooks-test-proxy-secret-0123456789abcdef';
const USER = 'operator';
const ORIGIN = 'https://admin.example.test';
const SIGNED_IN = { [PROXY_SECRET_HEADER]: SECRET, 'remote-user': USER };

const ENV = {
	SNOWBLOG_API_URL: 'http://api.test',
	SNOWBLOG_ADMIN_TOKEN_FILE: '/run/token',
	ADMIN_PROXY_SECRET_FILE: '/run/proxy-secret',
	ADMIN_ALLOWED_USERS: USER,
	ORIGIN
};
const FILES: Record<string, string> = {
	'/run/token': 'tok\n',
	'/run/proxy-secret': `${SECRET}\n`
};

function readFile(path: string): string {
	const contents = FILES[path];
	if (contents === undefined) throw new Error(`no fixture file at ${path}`);
	return contents;
}

async function respondTo(path: string, headers: Record<string, string>, method = 'GET') {
	const { handle } = await import('./hooks.server.js');
	const url = `${ORIGIN}${path}`;
	const locals: Partial<App.Locals> = {};
	const resolve = vi.fn(async () => new Response('resolved'));
	const event = {
		url: new URL(url),
		request: new Request(url, { method, headers }),
		route: { id: null },
		locals
	};
	const response = await handle({ event, resolve } as unknown as Parameters<typeof handle>[0]);
	return { response, resolve, locals };
}

const warnings = () => vi.mocked(console.warn).mock.calls.map(([line]) => String(line));

beforeEach(() => {
	initConfig(loadConfig(ENV, readFile));
	vi.spyOn(console, 'warn').mockImplementation(() => undefined);
});

afterEach(() => {
	vi.restoreAllMocks();
	vi.unstubAllEnvs();
});

describe('handle', () => {
	it('refuses a forged identity header that comes without the proxy secret', async () => {
		const { response, resolve, locals } = await respondTo('/blogs/', { 'remote-user': USER });
		expect(response.status).toBe(401);
		expect(response.headers.get('cache-control')).toBe('no-store');
		expect(await response.text()).toBe('sign in through the proxy');
		expect(resolve).not.toHaveBeenCalled();
		expect(locals.user).toBeUndefined();
		const [line, ...more] = warnings();
		expect(more).toEqual([]);
		expect(JSON.parse(String(line))).toEqual({
			event: 'request_refused',
			reason: 'missing_secret',
			path: '/blogs/'
		});
		expect(line).not.toContain(USER);
	});

	it('refuses a wrong proxy secret', async () => {
		const wrong = { [PROXY_SECRET_HEADER]: '0'.repeat(64), 'remote-user': USER };
		const { response, resolve } = await respondTo('/blogs/', wrong);
		expect(response.status).toBe(401);
		expect(resolve).not.toHaveBeenCalled();
		expect(warnings().join('\n')).not.toContain('0'.repeat(64));
	});

	it('refuses a request with no headers', async () => {
		const { response, resolve } = await respondTo('/blogs/', {});
		expect(response.status).toBe(401);
		expect(resolve).not.toHaveBeenCalled();
	});

	it('answers the health check without headers', async () => {
		const { response } = await respondTo('/blogs/healthz', {});
		expect(response.status).toBe(200);
		expect(await response.json()).toEqual({ status: 'ok' });
	});

	it('forbids an identity outside the allowlist, even with the proxy secret', async () => {
		const other = { [PROXY_SECRET_HEADER]: SECRET, 'remote-user': 'someone-else' };
		const { response, resolve } = await respondTo('/blogs/', other);
		expect(response.status).toBe(403);
		expect(await response.text()).toBe('forbidden');
		expect(resolve).not.toHaveBeenCalled();
	});

	it('serves an allowlisted identity that comes with the proxy secret', async () => {
		const { response, resolve, locals } = await respondTo('/blogs/', SIGNED_IN);
		expect(await response.text()).toBe('resolved');
		expect(resolve).toHaveBeenCalledOnce();
		expect(locals.user).toBe(USER);
	});

	it('refuses a cross-site form post from a signed-in operator', async () => {
		const crossSite = { ...SIGNED_IN, origin: 'https://elsewhere.example.test' };
		const { response, resolve } = await respondTo('/blogs/', crossSite, 'POST');
		expect(response.status).toBe(403);
		expect(resolve).not.toHaveBeenCalled();
	});
});

describe('init', () => {
	class ExitCalled extends Error {}

	let directory: string;

	beforeEach(() => {
		directory = mkdtempSync(join(tmpdir(), 'snowblog-admin-hooks-'));
	});

	afterEach(() => {
		rmSync(directory, { recursive: true, force: true });
	});

	function writeSecretFile(name: string, contents: string): string {
		const path = join(directory, name);
		writeFileSync(path, contents, { mode: 0o600 });
		return path;
	}

	// Runs init with every variable set explicitly and reports how the process was told to stop.
	async function startWith(overrides: Record<string, string>) {
		const env = {
			SNOWBLOG_API_URL: 'http://api.test',
			SNOWBLOG_ADMIN_TOKEN_FILE: writeSecretFile('token', 'tok\n'),
			ADMIN_PROXY_SECRET_FILE: '',
			ADMIN_ALLOWED_USERS: USER,
			ADMIN_IDENTITY_HEADER: '',
			ORIGIN,
			SNOWBLOG_ADMIN_METRICS_LISTEN: '',
			...overrides
		};
		for (const [name, value] of Object.entries(env)) vi.stubEnv(name, value);
		const exit = vi.spyOn(process, 'exit').mockImplementation(() => {
			throw new ExitCalled();
		});
		const printed = vi.spyOn(console, 'error').mockImplementation(() => undefined);
		const { init } = await import('./hooks.server.js');
		expect(() => init()).toThrow(ExitCalled);
		return {
			code: exit.mock.calls[0]?.[0],
			lines: printed.mock.calls.map(([line]) => String(line))
		};
	}

	it('refuses to start without ADMIN_PROXY_SECRET_FILE, in one line', async () => {
		const { code, lines } = await startWith({});
		expect(code).toBe(1);
		expect(lines).toHaveLength(1);
		expect(lines[0]).toMatch(/^snowblog-admin cannot start: [^\n]*ADMIN_PROXY_SECRET_FILE[^\n]*$/);
	});

	it('refuses a short proxy secret without printing it', async () => {
		const marker = 'short-proxy-secret-marker';
		const { code, lines } = await startWith({
			ADMIN_PROXY_SECRET_FILE: writeSecretFile('proxy-secret', `${marker}\n`)
		});
		expect(code).toBe(1);
		expect(lines).toHaveLength(1);
		expect(lines[0]).toMatch(/^snowblog-admin cannot start: [^\n]*ADMIN_PROXY_SECRET_FILE/);
		expect(lines[0]).not.toContain(marker);
	});
});
