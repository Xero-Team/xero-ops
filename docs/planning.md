# Projects, roadmap and issue board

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

~~~sh
xero-ops login --server https://ops.example.org --open
xero-ops whoami
xero-ops project list
xero-ops board Nilix --number 456
xero-ops board zpdf --unlinked --json
xero-ops plan gantt Nilix --weeks 16
~~~

Enter the terminal's eight-character code only at the matching Ops site. If the browser is on a different device, omit `--open` and use the URL shown. The code expires after five minutes. The CLI stores a local session in `$XDG_CONFIG_HOME/xero-ops/cli.json` or `$HOME/.config/xero-ops/cli.json` with owner-only permissions on Unix. Use a separate `--session-file` for each server. HTTPS is required except for loopback. The terminal can also use `XERO_OPS_URL`. The terminal never needs a GitHub client secret.

## Edit projects and plans

~~~sh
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
xero-ops plan export > data/workspace-backup.json
xero-ops logout
~~~

On a task with a repository use `--github 42,56` to bind numbers and `--github none` to clear. Use `--after none` to remove prerequisites. The board only displays matches from the same repository. A task cannot have more than 32 prerequisites or 32 explicit GitHub numbers.

## Preview documents

The CLI reads UTF-8 text from a regular local file, stdin (`-`) or a public GitHub blob URL with a simple branch or commit and path. The maximum size is 512 KiB. Document reads happen on the CLI machine. Unchecked boxes are the default. Opt into numbered lists or tables with ID and Work columns. The parser skips checked items and fenced examples. It cannot detect whether work described in prose has already shipped.

~~~sh
xero-ops draft examples/roadmap.md --section "Next milestone" --days 3
xero-ops draft examples/roadmap.md --section Packages --table
xero-ops plan import Nilix --section "Short term" --table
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

The server owns a single workspace file and a sibling lock file. Only one process may write a workspace. Live servers default to `data/workspace.json`. A new file starts with the policy's GitHub repositories. Existing files retain user edits across restarts. The maximum is 128 projects, 4,000 tasks and 16 MiB on disk. Each write request is limited to 256 KiB.

Keep the workspace private, including change history and notes. Back it up separately from the CI report cache. To restore, stop the service, preserve a copy of its current data, install a reviewed `plan export` file at the configured path with owner-only permissions, then restart and verify the revision. The current CLI export contains the full workspace. Protect it accordingly.
