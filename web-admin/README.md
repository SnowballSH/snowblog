# web-admin

A SvelteKit backend-for-frontend (BFF) that gives operators a browser UI for
managing snowblog content: creating, editing, previewing, publishing, and
unpublishing Typst posts against the existing snowblog admin API. Browser
JavaScript never talks to the admin API directly — every request to
snowblog, including the bearer token that authorizes it, is made from server
routes running in this app.

The app trusts a reverse proxy in front of it to authenticate the operator
and forward their identity in a header. It believes that header only beside a
shared secret the proxy presents on every request, and it never renders
anything, or proxies any admin API call, without both. See
[Proxy boundary](#proxy-boundary).

## Configuration

The app fails closed: it refuses to start unless every required variable is
present and valid.

| Variable                        | Meaning                                                                                                                     | Behavior when missing     |
| ------------------------------- | --------------------------------------------------------------------------------------------------------------------------- | ------------------------- |
| `SNOWBLOG_API_URL`              | Origin of the snowblog admin API this app calls                                                                             | refuse to start           |
| `SNOWBLOG_ADMIN_TOKEN_FILE`     | Path to a file holding the bearer token used to authenticate to the admin API                                               | refuse to start           |
| `ADMIN_PROXY_SECRET_FILE`       | Path of a file holding the secret the proxy sends in `X-Snowblog-Admin-Proxy-Secret`, at least 32 characters after trimming | refuse to start           |
| `ADMIN_IDENTITY_HEADER`         | Name of the request header carrying the authenticated operator's username                                                   | defaults to `Remote-User` |
| `ADMIN_ALLOWED_USERS`           | Comma-separated allowlist of usernames permitted to use the dashboard                                                       | refuse to start           |
| `ORIGIN`                        | Public origin of this app, used for SvelteKit's built-in origin checking on form submissions                                | refuse to start           |
| `SNOWBLOG_ADMIN_METRICS_LISTEN` | Address the Prometheus exposition endpoint listens on                                                                       | metrics stay disabled     |
| `BODY_SIZE_LIMIT`               | Largest request body the server accepts; must exceed the snowblog API's asset limit                                         | defaults to `512K`        |

There is no partial startup: without a usable identity header configuration,
a readable, non-empty token file and a readable proxy-secret file of at least
32 characters, the app does not serve requests. It prints one line,
`snowblog-admin cannot start: <reason>`, naming the variable at fault and never
anything read from a file, and exits with status 1 before it opens its port.

`BODY_SIZE_LIMIT` is read by the adapter-bun server and bounds every form
submission: multipart asset uploads, and translation sources, which travel
URL-encoded and grow in transit. Bun answers a request over the limit with an
empty 413 before it reaches the app or the API, so keep the limit above the
API's asset limit (`SNOWBLOG_MAX_ASSET_BYTES`, 5 MiB by default).
`Containerfile.admin` sets it to `8M`; raise both together.

## Development

```sh
bun install
(umask 077 && openssl rand -hex 32 > /path/to/proxy-secret)
SNOWBLOG_API_URL=http://127.0.0.1:8080 \
SNOWBLOG_ADMIN_TOKEN_FILE=/path/to/token \
ADMIN_PROXY_SECRET_FILE=/path/to/proxy-secret \
ADMIN_ALLOWED_USERS=dev \
ORIGIN=http://localhost:5173 \
bun run dev
```

In development nothing running locally injects the two headers the app
requires, so inject them yourself with any header-modifying HTTP client (a
browser extension, a local reverse proxy, or `curl -H`) so the app can
authorize requests as `dev`. For example, with `curl`:

```sh
(umask 077 && printf 'X-Snowblog-Admin-Proxy-Secret: %s\nRemote-User: dev\n' \
  "$(cat /path/to/proxy-secret)" > /path/to/headers)
curl -H @/path/to/headers http://localhost:5173/blogs/
```

Other useful scripts: `bun run build`, `bun run check`, `bun run lint`,
`bun run format`, `bun run test`.

## Proxy boundary

The app has no sign-in page of its own. It runs behind a reverse proxy that
authenticates the operator and sets two headers on every request it forwards:

| Header                                     | Meaning                                                                                                                                |
| ------------------------------------------ | -------------------------------------------------------------------------------------------------------------------------------------- |
| `X-Snowblog-Admin-Proxy-Secret`            | Proves the request came through the proxy. Compared in constant time with the contents of the file named by `ADMIN_PROXY_SECRET_FILE`. |
| `Remote-User` (or `ADMIN_IDENTITY_HEADER`) | The operator the proxy authenticated. Believed only beside the secret, and must be listed in `ADMIN_ALLOWED_USERS`.                    |

`handle` in `src/hooks.server.ts` runs `resolveIdentity`
(`src/lib/server/identity.ts`) on every request except `/blogs/healthz`, which
is exempt by its path:

- no secret, a wrong secret, or no user: `401 sign in through the proxy`;
- the right secret with a user outside the allowlist: `403 forbidden`;
- otherwise the cross-site check runs and the request proceeds with
  `locals.user` set.

A refused request reaches no route and makes no admin API call. Both refusals
are `text/plain` with `Cache-Control: no-store`, and each is logged as one line,
`{"event":"request_refused","reason":…,"path":…}`, never with a header value.

The presented secret is hashed with SHA-256 and compared with the digest of the
configured one using `timingSafeEqual`, so a guess of any length is refused
without revealing the secret's length; the app keeps only that digest after
start-up. A header sent twice arrives as its values joined with `, `, so a
doubled secret no longer matches and a doubled user is never in the allowlist,
which is split on commas.

The proxy must overwrite both headers on every request it forwards, whatever
the client sent, and keep the secret out of its own logs. Listening on
loopback, or on a private network, is not the boundary: anything that can reach
the port without the secret gets `401`.

The client build under `/blogs/_app/` (the dashboard's scripts, styles and
Typst grammar WASM) is served by the adapter-bun server before `handle` runs,
so it needs neither header. It holds no post data, and nothing a user wrote may
be put there.

## Base path

The app is mounted under `/blogs` (`paths.base` in the `sveltekit()` options
in `vite.config.ts`), so every route, redirect, form action, and built asset
URL lives under `/blogs/...` and the health check is served at
`/blogs/healthz`. `paths.relative` is `false`, so `resolve()` from
`$app/paths` always returns the full `/blogs/...` path, on the server as in
the browser, rather than one relative to the request being handled. A request
outside that prefix is not routed at all. The root path is deliberately left
free for a future top-level admin dashboard to live at the domain root.

## Genericity

This app's code never names a specific deployment: no reverse proxy,
identity provider, hosting platform, or hostname. Every fact about where and
how it runs — the API it talks to, who may use it, where it is reachable —
arrives as configuration. It is deployable standalone, wherever a caller can
supply the variables above and put a proxy in front of it that sets the
identity header after authenticating the operator and presents the shared
secret.
