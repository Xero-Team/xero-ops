# Policy reference

Use a trusted local policy. Run `xero-ops check --config examples/projects.toml --json` to see every selected observation, or `xero-ops serve --help` for server options. An optional `XERO_GITHUB_TOKEN` may be provided to the process for private repositories or higher limits. Limit access to the selected repositories with read-only Metadata, Actions and Contents. The collector sends that credential only to api.github.com and does not follow redirects.

## GitHub

Each `[[project]]` declares `name = "owner/repository"` and at least one `[[project.check]]`. A project may opt into an exact `profile` match against the repository's `xero_ops_profile` property. Profiles do not provide authorization. Check sources are unique in a project. Use filenames such as `ci.yml` as sources, or set `workflow` separately. Optional `jobs` must each match a single successful job by exact name. Choose simple branch names, for example `main`.

| Kind | Required fields | Semantics |
|---|---|---|
| `head` | branch and event = "push" | Evaluate the branch head captured at collection time. Use one tracked branch per project. |
| `candidate` | branch and event = "push" or "workflow_dispatch" | Only runs matching the configured 40-character SHA qualify. |
| `candidate` with event = "receipt" | matching receipt SHA | Human evidence for that exact release candidate. Leave branch unset. |
| `daily` or `weekly` | branch, goal, due_hour_utc | Scheduled runs grouped by creation date. Weekly means Sunday UTC. |
| `fresh` | max_age_minutes | Operator receipts or a locally configured JSON health endpoint. |

Areas `release`, `runtime` and `recovery` are evaluated independently. `context` rows are informational. A required failure blocks its area. Missing evidence, an in-progress run, cancellation, missing job or an expired observation leaves the area unverified. A workflow failure is recorded as a failure even when a subtask was cancelled. Jobs of completed attempts are cached in process. If the latest run is retried it is checked again using its new attempt ID. Pagination is bounded to 1,000 entries per query. A calendar gap interrupts the streak. Delayed schedules that cross a UTC day boundary may need manual review.

For Nilix, set the exact release SHA under `[candidates]`. The main CI row is informational. Three receipts cover scope, reviewer attestations and signed assets with release notes. The weekly policy also requires the two named 16-vCPU jobs. See the [upstream release conditions](https://github.com/Zero-kernel/Nilix-docs/blob/main/roadmap.md#L350). For zpdf, the example requires both CI and native save ACL at the same head. Adjust these local rules for your own process.

## Service and recovery records

Try `check --config examples/self-hosted.toml --receipts examples/receipts.json`. The old restore record is intentionally stale. The two HTTP checks will show missing settings until you supply trusted endpoints in `XERO_URL_HEALTH` and `XERO_URL_QUEUE`. Endpoint settings accept HTTPS or local HTTP without a password or query. A JSON health response needs `{"status":"ok"}`. For a queue, configure `queue_for = "owner/repo"`. A missing repositories entry is unknown. A matching entry with zero visible items means the visible queue is empty.

Use `--receipts PATH` for either check or serve. Keep a private JSON array of records with project, source, UTC at, outcome and a short non-sensitive note. Include sha for a release receipt. Use a neutral evidence reference in the note. Record which backup was restored, the isolated target, the time taken and the validation outcome. Operators are responsible for verifying the underlying evidence. Local records cannot replace automated GitHub results.

## Operations

The polling service saves the last complete report by renaming a temporary file in the cache directory. An HTTP or GitHub read error is shown as incomplete. An explicit failing test is still a complete observation. After a restart, prior data is available from `/api/last-good` for the same ordered project list until a successful refresh. Use the GitHub collection timestamp when assessing workflow data. For private projects protect both the cache and downloads. Choose either [GitHub organization login](github.md) or one local account. For local credential rotation replace the password file and restart the service. The server does not trust client-supplied identity headers.

## Sign-in and proxy configuration

For local mode use one randomly generated password of 32 to 256 printable ASCII characters without spaces. Restrict the file to its owner. The page at `/login` and its static assets contain no project data. The browser uses a host-only HttpOnly cookie, and the process keeps a fingerprint of the random session identifier in memory. Local browser sessions last up to 12 hours. GitHub browser sessions last up to one hour. A restart ends browser and temporary CLI sessions. [Remembered devices](github.md#remembered-devices) use a separate registry and expiry. Use `--device-days 0` to invalidate remembered logins and disable new ones. The 257th session replaces the oldest of 256. Five failed attempts in a 30-second window trigger a shared cooldown for the account. A throttled login returns 429 with a `Retry-After` value in seconds.

The server always listens on `127.0.0.1`. It accepts the loopback IP and `localhost` at the bound port. Register each additional browser address explicitly. For example, use `--origin http://127.0.0.1:19843` with a local SSH forward on port 19843. An HTTP address must be loopback, private IPv4, or in the shared IPv4 range used by Tailscale. The operator is responsible for ensuring encryption on any remote path. Use a dedicated hostname because cookies are shared across ports on the same host.

For an HTTPS reverse proxy, add `--origin https://ops.example.org` to the service command. Serve the app at the root of that dedicated hostname. Terminate TLS at the proxy, redirect HTTP traffic to HTTPS and preserve the external Host including any non-default port. Forward the browser's original Origin header unchanged. Keep the upstream on loopback. The app selects Secure, host-prefixed cookies for the configured HTTPS origin. It does not infer HTTPS from forwarded headers. Declaring an origin does not provision DNS or TLS.

The following Nginx location belongs inside the matching TLS server block. For GitHub mode and plan imports, use the [additional proxy rules](github.md#proxy-settings). Configure your own certificate and rate limits, and keep passwords, cookies and request bodies out of proxy logs.

~~~nginx
location / {
    proxy_pass http://127.0.0.1:9843;
    proxy_http_version 1.1;
    proxy_set_header Host $http_host;
    proxy_set_header Connection "";
    proxy_set_header Authorization "";
    proxy_cache off;
}
~~~

### HTTP clients

For interactive use, pair the [Ops CLI](planning.md) in a signed-in browser. HTTP clients should use a private cookie jar. Send the matching `Origin` header on each POST. An anonymous dashboard visit redirects to the login page. Protected API and export requests return 401 without a browser authentication challenge.

| Method | Route | Contract |
|---|---|---|
| POST | `/api/login` | In local mode only. Send JSON with string fields `username` and `password` and content type `application/json`. A successful response is 204 with Set-Cookie. |
| GET | `/api/session` | Returns the username, remaining seconds, verified organizations and available boards. |
| GET | `/api/report` | Returns the current collection. A 503 response may mean the first poll is pending. |
| POST | `/api/logout` | Revokes this session or device, clears the cookie and returns 204. |
| GET | `/api/cli/devices` | Lists the signed-in browser user's remembered devices. |
| POST | `/api/cli/revoke` | Revokes one of the signed-in browser user's device IDs. |

For planning clients use the board keys returned by `GET /api/session`. Read `/api/workspace?space=personal` or `/api/board?space=org:NAME`. The first authorized organization is the default in GitHub mode. Requests use the signed-in identity. Other users’ personal boards cannot be selected. For an edit, POST to the same workspace URL with `X-Xero-Space` copied from the GET response and the current revision in the JSON body. This header guards against switching accounts or boards in an old tab. Authentication is still required. A missing binding in GitHub mode returns 428. A mismatch or stale revision returns 409. An unavailable board returns 403. A single local account may omit the binding.

If a client only needs a fresh local report, `xero-ops check --config examples/projects.toml --json` works without a browser session.
