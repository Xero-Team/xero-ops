# Projects, roadmap and issue board

## Choose a board

With GitHub sign-in, **Personal** holds your projects. In Ops, only your account can view or edit this board. Each verified organization has a separate board where its members can work together. Choose the organization before adding a team project. A member can also add a public repository they maintain outside that organization. Personal projects never appear on the organization board automatically. The same repository can be tracked independently on different boards.

The board switcher is available in Planning and Board. The editor shows the audience before you save. A link such as `/plans?space=org:Zero-kernel#project/1` keeps its board through sign-in. A personal link resolves to the recipient’s own board. The application checks board access on each request. Personal and organization boards have independent project IDs, revisions, history and task links. Release checks list the authorized organizations’ configured projects. They do not use the planning board as a filter.

Selecting a board keeps the current view on screen until the new one is ready. If the request fails, the current board and filters stay in place. Select the destination again to retry. A successful switch clears the old filters and keeps your Gantt or List preference. Browser Back and Forward also work.

The first page includes just the selected board. Hovering or focusing a tab can start one read of that board, held in page memory for up to two seconds. Only versioned scripts and styles are eligible for the browser HTTP cache. Pages and API responses use `no-store`.

## Start in the browser

Use **Planning** to add a project. An optional GitHub repository supplies public metadata for the board. An optional public GitHub Markdown link can supply the default import source. A planning project lives in Ops. Adding one preserves GitHub settings and existing release rules.

- Create tasks with inclusive dates, progress, owner, notes, source and same-project prerequisites. A milestone has a single date. A dashed bar indicates a proposed date. Clear **Suggested dates** after review.
- Choose two weeks, six weeks, four months, one year or **Fit**. The vertical marker shows today. Dragging a bar opens a preview. Saving the edit commits the new dates. A touch user can open the same editor by tapping the task.
- Switch to the list for small screens. Filter on status, project, owner, title or a ticket number. Use the history panel for the last 100 changes.
- Each edit is checked against the revision the editor saw. If someone else has saved a change, copy your unsaved text, refresh the workspace and reconcile. Dependency cycles are rejected. Dates may overlap and the editor warns when a prerequisite overlaps. Rescheduling a task leaves other dates unchanged.
- Archive a project to freeze edits. Select the archived project in the filter and edit its title row to restore it. Before removing a task, remove its dependencies from downstream tasks.

## Read the board

![Simulated issue, PR and plan links](board.png)

Every card can hold one issue, several PRs and several tasks. An open PR without a matching issue gets its own card. Unlinked tasks are visible as roadmap-only cards. The indicators track different things. A merged PR can coexist with an open issue. A closed issue can have a planned follow-up, and closing the issue does not change task progress.

Use the project, roadmap item, relationship or number filters. Choose **Plan** on a ticket to attach it to an existing task or create one. Enter issue or PR numbers from the same repository in the task editor. Remove explicit numbers there to detach them. To change the repository on a project, clear its explicit links first.

| Evidence | Meaning |
|---|---|
| GitHub link | The dated GitHub GraphQL export identified a closing relationship in this repository. |
| Mention | The PR or a plan mentions a same-repository number or GitHub URL. A mention need not close the issue. |
| Document | A task with a source includes a matching number or URL in its title or note. Review these hints against the source. |
| Linked | An explicit number is stored on the task. A match on a PR can also surface on its related issues. |
| Unknown | The referenced number is outside the available snapshot. |

The board fetches [public repository issues and PRs](https://docs.github.com/en/rest/issues/issues#list-repository-issues) with no user or App token. Only numbers, titles, states, timestamps and reference relationships are used in the board response. It reads up to 200 open entries plus 100 recently updated closed entries per repository. It prioritizes the release projects, rotating other projects in batches of up to four repositories per interval. The interval is at least 30 minutes. GitHub rate limits also affect the release collector. The page refresh button rereads the current snapshot. A collection failure shows an incomplete status and can retain the previous in-memory result. Restarting the process starts a fresh collection. Pass `--no-board-sync` to disable board requests.

An operator can add a **dated** snapshot of [GitHub closing links](https://docs.github.com/en/issues/tracking-your-work-with-issues/using-issues/linking-a-pull-request-to-an-issue). Run the optional helper with Python 3 and an authenticated GitHub CLI on the operator's computer. It selects up to 200 open and 100 recently updated closed or merged PRs and up to 50 closing references per PR. It accepts public repositories and exports only the timestamp, repository names and issue/PR number pairs.

~~~sh
mkdir -p data
python3 scripts/export-links.py Zero-kernel/Nilix Xero-Team/zpdf > data/links.next.json &&
  mv data/links.next.json data/github-links.json
~~~

Supply `--link-evidence data/github-links.json` to the service. Replace the file after a new export. It is reread on each board collection. Public states and references refresh independently. The original link observation time remains visible on the board.

## Pair the CLI

[Install with Homebrew](../README.md#install-the-cli) or put the release executable on your path. Homebrew also provides the shorter `xops` command. Use the HTTPS origin of your own instance. A GitHub deployment can set your personal board as the default at login.

```sh
xops login --server https://ops.example.org --remember --device "Work Mac" --space personal --open
xops current
xops spaces
xops project list
xops --space Zero-kernel board Nilix --number 456
xops --space Xero-Team board zpdf --unlinked --json
xops --space Zero-kernel plan gantt Nilix --weeks 16
```

1. Enter the eight-character code only on the matching Ops site within five minutes. Check the account and device details. If your browser is on another computer, omit `--open` and follow the displayed URL. Never approve an unsolicited code.
2. On a shared computer omit `--remember`. A temporary CLI login expires with the original browser session deadline. A remembered login has its own fixed lifetime, 30 days by default. Check `xops current` for expiry and [membership requirements](github.md#remembered-devices).
3. Run `xops logout` to revoke this terminal and remove its local profile. To revoke a lost terminal, open `/cli` in a signed-in browser and confirm removal beside its name. Signing out of the browser leaves remembered terminals connected.

The local profile contains an Ops credential. Keep `$XDG_CONFIG_HOME/xero-ops/cli.json` or `$HOME/.config/xero-ops/cli.json` private. Unix permissions must be owner-only. The profile saves the server address, so the next command can run from any directory. Use a different `--session-file` for each server or account. `--server` and `XERO_OPS_URL` cannot redirect a saved login to another server. Only loopback may use HTTP. No GitHub secret is needed on the client.

### Choose a default workspace

```sh
xops use Zero-kernel
xops current --json
xops plan list Nilix
xops use personal
xops --space Xero-Team project list
xops current
```

The last command still shows `personal`. For each board command, precedence is `--space`, then `XERO_OPS_SPACE`, then the saved default. `xops spaces` marks the saved board. `xops use` validates the selected board against the current account before saving. `xops use --clear` clears the saved default. If no selector remains, GitHub mode reads the first authorized organization and blocks edits until you choose a board. In local mode omit the selector or use `local`. To select an organization with a reserved name, use `org:NAME`.

Only an explicit `--space` on `login` sets a new default while pairing. Signing in again otherwise preserves your prior selection only when the user and board bindings still match. A denied or renamed board never silently redirects a write to a different board. Run `xops spaces` and choose a new default if the old board is unavailable.

## Edit projects and plans

~~~sh
xero-ops use personal
xero-ops project add "Demo" --summary "Prepare a beta"
xero-ops plan add Demo "Review" --start 2027-01-04 --end 2027-01-08 --tentative
xero-ops plan list Demo --json
~~~

Use the numeric task ID returned by the previous commands. In the following example the task is 12. Use `--github` only on projects with a repository.

~~~sh
xero-ops plan edit 12 --progress 50 --owner alex --tentative=false
xero-ops plan add Demo "Beta" --start 2027-01-10 --milestone --after 12
xero-ops plan edit 12 --status done
xero-ops plan history
xero-ops plan export > data/personal-backup.json
~~~

On a task with a repository use `--github 42,56` to bind numbers and `--github none` to clear. Use `--after none` to remove prerequisites. The board only displays matches from the same repository. A task cannot have more than 32 prerequisites or 32 explicit GitHub numbers.

## Preview documents

The CLI reads UTF-8 text from a regular local file, stdin (`-`) or a public GitHub blob URL with a simple branch or commit and path. The maximum size is 512 KiB. Document reads happen on the CLI machine. Unchecked boxes are the default. Opt into numbered lists or tables with ID and Work columns. The parser skips checked items and fenced examples. It cannot detect whether work described in prose has already shipped.

~~~sh
xero-ops draft examples/roadmap.md --section "Next milestone" --days 3
xero-ops draft examples/roadmap.md --section Packages --table
xero-ops --space Zero-kernel plan import Nilix --section "Short term" --table
~~~

Import defaults to a preview. For a repeatable import, save the exact array you reviewed, then apply it against the revision printed by the preview. The example assumes revision 7. A changed workspace requires a new preview.

~~~sh
xero-ops draft examples/roadmap.md --section "Next milestone" > proposed.json
xero-ops plan import Demo proposed.json --from-json
xero-ops plan import Demo proposed.json --from-json --revision 7 --apply
~~~

For optional AI-assisted scheduling, `xero-ops draft FILE --prompt` emits a prompt containing the selected document. Review it locally before using your own tool. Ops has no hosted model or model credentials. Feed the resulting JSON array to `draft FILE --from-json` for validation, then preview and apply as above. The `--source` flag sets the source on every imported row. Imported JSON dates always start as suggestions.

~~~json
[
  {"title":"Test beta","start":"2027-01-04","end":"2027-01-06","github":[42]},
  {"title":"Review","start":"2027-01-07","end":"2027-01-07","milestone":true,"depends_on":[1]}
]
~~~

An import accepts 1–64 tasks. Dependency numbers are one-based **rows of that batch**. The service assigns permanent task IDs after validation. Duplicated import titles, missing rows, cycles, invalid dates or stale revisions reject the entire batch. Normal task dates must be in 2000–2100 and at most 3,660 days apart. A planned task has zero progress. A done task has 100%.

## Storage and recovery

The server stores one file at `data/workspace.json` by default and holds a sibling lock for its lifetime. Run one writer. The maximum per board is 128 projects, 4,000 tasks and 16 MiB. The complete GitHub board file is limited to 128 MiB. A single mutation can contain up to 256 KiB.

- Back up the file before upgrading. In GitHub mode the first opening of an old single-board file saves an exact sibling copy named `workspace.json.before-spaces-<timestamp>` and splits projects by repository owner. The owner must match a configured organization. Task IDs, dependencies, activities and revision numbers are preserved. New boards start empty. Local account mode retains its original format.
- The file stores organization and personal boards by immutable GitHub ID. Unmatched legacy projects are kept under `unassigned` without web access or background collection. Review these offline. To assign them before rollout, correct the owner or allowlist on a private copy of the original data and repeat the migration there. Verify the result before any users start editing.
- Protect the entire file, history and backups with operating system permissions. Personal board privacy applies within Ops. Host administrators with filesystem access can read stored data. GitHub receives the owner and repository name for public issue collection. Task titles, notes and edits stay on the server.
- `xero-ops --space personal plan export` exports only the selected board. For full disaster recovery, stop the service, preserve the current file, install a verified **full** backup with mode 0600, restart and verify board counts. To roll back to 0.2.x, restore both the previous executable and the previous single-board file. Preserve the newer library separately to reconcile any later work.

Sign out with `xero-ops logout` and clear the example environment setting with `unset XERO_OPS_SPACE`.
