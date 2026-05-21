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

The polling service saves the last complete report by renaming a temporary file in the cache directory. An HTTP or GitHub read error is shown as incomplete. An explicit failing test is still a complete observation. After a restart, prior data is available from `/api/last-good` for the same ordered project list until a successful refresh. Use the GitHub collection timestamp when assessing workflow data. For private projects protect both the cache and downloads. The v0.1 viewer has one local account per deployment. For key rotation replace the password file and restart the service. The server does not trust client-supplied identity headers.
