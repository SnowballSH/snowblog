import { afterEach, describe, expect, it, vi } from 'vitest';
import { AdminApi, ApiError, type Fetch, MUTATION_TIMEOUT_MS, READ_TIMEOUT_MS } from './client.js';

const config = {
	apiUrl: 'http://api.test',
	adminToken: 'tok',
	identityHeader: 'remote-user',
	allowedUsers: new Set(['a']),
	proxySecretDigest: new Uint8Array(32),
	origin: 'https://o.test',
	metricsListen: null
};

function jsonResponse(status: number, body: unknown): Response {
	return new Response(JSON.stringify(body), {
		status,
		headers: { 'content-type': 'application/json' }
	});
}

function htmlResponse(status: number, body: string): Response {
	return new Response(body, {
		status,
		headers: { 'content-type': 'text/html' }
	});
}

const hangUntilAborted: Fetch = (_input, init) =>
	new Promise((_resolve, reject) => {
		const signal = init?.signal;
		signal?.addEventListener('abort', () => reject(signal.reason));
	});

function fakeTimerTimeoutSignal(ms: number): AbortSignal {
	const controller = new AbortController();
	setTimeout(() => controller.abort(new DOMException('timed out', 'TimeoutError')), ms);
	return controller.signal;
}

interface Settlement {
	settled: () => boolean;
	outcome: Promise<unknown>;
}

function settlement(attempt: Promise<unknown>): Settlement {
	let settled = false;
	const markSettled = (value: unknown): unknown => {
		settled = true;
		return value;
	};
	return { settled: () => settled, outcome: attempt.then(markSettled, markSettled) };
}

describe('AdminApi', () => {
	it('sends the bearer token and quoted If-Match on mutations', async () => {
		const fetchFn = vi.fn().mockResolvedValue(jsonResponse(200, { slug: 's', revision: 4 }));
		const api = new AdminApi(config, fetchFn);
		await api.publish('s', 3);
		const [url, init] = fetchFn.mock.calls[0];
		expect(url).toBe('http://api.test/api/v1/admin/posts/s/publish');
		expect(init.headers.get('authorization')).toBe('Bearer tok');
		expect(init.headers.get('if-match')).toBe('"3"');
	});
	it('discards the draft with the revision precondition', async () => {
		const fetchFn = vi.fn().mockResolvedValue(jsonResponse(200, { slug: 's', revision: 5 }));
		const api = new AdminApi(config, fetchFn);
		const post = await api.discardDraft('s', 4);
		const [url, init] = fetchFn.mock.calls[0];
		expect(url).toBe('http://api.test/api/v1/admin/posts/s/discard');
		expect(init.method).toBe('POST');
		expect(init.headers.get('if-match')).toBe('"4"');
		expect(post.revision).toBe(5);
	});
	it('maps 412 to a conflict ApiError', async () => {
		const fetchFn = vi
			.fn()
			.mockResolvedValue(jsonResponse(412, { status: 412, detail: 'revision mismatch' }));
		const api = new AdminApi(config, fetchFn);
		const error = await api.publish('s', 3).catch((e) => e);
		expect(error).toBeInstanceOf(ApiError);
		expect(error.conflict).toBe(true);
		expect(error.problem.detail).toBe('revision mismatch');
	});
	it('synthesizes a Problem from a non-JSON error body', async () => {
		const fetchFn = vi
			.fn()
			.mockResolvedValue(htmlResponse(502, '<html><body>Bad Gateway</body></html>'));
		const api = new AdminApi(config, fetchFn);
		const error = await api.publish('s', 3).catch((e) => e);
		expect(error).toBeInstanceOf(ApiError);
		expect(error.problem.status).toBe(502);
		expect(error.conflict).toBe(false);
	});
	it('unwraps the posts envelope from listPosts', async () => {
		const fetchFn = vi.fn().mockResolvedValue(jsonResponse(200, { posts: [{ slug: 'x' }] }));
		const api = new AdminApi(config, fetchFn);
		expect(await api.listPosts()).toEqual([{ slug: 'x' }]);
	});
	it('unwraps the save envelope from putTranslation', async () => {
		const fetchFn = vi
			.fn()
			.mockResolvedValue(jsonResponse(200, { post: { slug: 'x', revision: 5 }, render: {} }));
		const api = new AdminApi(config, fetchFn);
		const post = await api.putTranslation('x', 4, 'en', {
			title: 't',
			description: '',
			source: 'b'
		});
		expect(post.revision).toBe(5);
	});
	it('returns preview failures as a value, not an exception', async () => {
		const fetchFn = vi
			.fn()
			.mockResolvedValue(
				jsonResponse(200, { status: 'failed', diagnostics: [{ message: 'bad' }] })
			);
		const api = new AdminApi(config, fetchFn);
		const result = await api.preview('s', 'src');
		expect(result.status).toBe('failed');
	});
});

describe('AdminApi timeouts', () => {
	afterEach(() => {
		vi.useRealTimers();
		vi.restoreAllMocks();
	});

	function hangingApi(): AdminApi {
		vi.useFakeTimers();
		vi.spyOn(AbortSignal, 'timeout').mockImplementation(fakeTimerTimeoutSignal);
		return new AdminApi(config, hangUntilAborted);
	}

	it('maps an unanswered read onto a 504 ApiError once the read timeout elapses', async () => {
		const attempt = settlement(hangingApi().listPosts());

		await vi.advanceTimersByTimeAsync(READ_TIMEOUT_MS - 1);
		expect(attempt.settled()).toBe(false);

		await vi.advanceTimersByTimeAsync(1);
		const error = await attempt.outcome;
		expect(error).toBeInstanceOf(ApiError);
		expect(error).toMatchObject({ conflict: false, problem: { status: 504 } });
	});

	it('gives mutations the long timeout before mapping them onto a 504 ApiError', async () => {
		const attempt = settlement(hangingApi().publish('s', 3));

		await vi.advanceTimersByTimeAsync(MUTATION_TIMEOUT_MS - 1);
		expect(attempt.settled()).toBe(false);

		await vi.advanceTimersByTimeAsync(1);
		const error = await attempt.outcome;
		expect(error).toBeInstanceOf(ApiError);
		expect(error).toMatchObject({ conflict: false, problem: { status: 504 } });
	});

	it('gives preview the long timeout', async () => {
		const attempt = settlement(hangingApi().preview('s', 'src'));

		await vi.advanceTimersByTimeAsync(READ_TIMEOUT_MS);
		expect(attempt.settled()).toBe(false);

		await vi.advanceTimersByTimeAsync(MUTATION_TIMEOUT_MS - READ_TIMEOUT_MS);
		expect(await attempt.outcome).toMatchObject({ problem: { status: 504 } });
	});

	it('propagates a caller abort to the preview request as an abort, not a timeout', async () => {
		const caller = new AbortController();
		const attempt = settlement(hangingApi().preview('s', 'src', caller.signal));

		caller.abort();
		const error = await attempt.outcome;
		expect(error).not.toBeInstanceOf(ApiError);
		expect(error).toBeInstanceOf(DOMException);
		expect((error as DOMException).name).toBe('AbortError');
	});
});
