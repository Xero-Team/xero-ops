# Xero Ops

[![CI](https://github.com/Xero-Team/xero-ops/actions/workflows/ci.yml/badge.svg)](https://github.com/Xero-Team/xero-ops/actions/workflows/ci.yml) · [MIT](LICENSE) · [中文指南](docs/zh-CN.md) · [Configuration](docs/configuration.md)

Xero Ops is a self-hosted workspace for open-source maintainers. Plan a release on a Gantt chart, connect the roadmap to issues and pull requests, then verify the exact candidate commit. Each member gets a personal board and a shared board for each allowed organization. The browser and CLI edit the same versioned plans. GitHub access is read-only.

![Project timeline with simulated tasks](docs/planning.png)

| View | What you can do |
| --- | --- |
| **Planning** | Create projects, edit milestones and dependencies, drag a bar to preview a date change and review recent edits. |
| **Board** | Track open issues and PRs, find unplanned work and distinguish GitHub closing links from text references. |
| **Release checks** | Inspect candidate evidence and streaks. Keep planned progress separate from CI and recovery results. |
| **CLI** | Pair in the browser, preview Markdown or JSON schedules, import a batch, and view a weekly timeline. |

[Planning and CLI](docs/planning.md) · [GitHub App login](docs/github.md) · [Board screenshot](docs/board.png) · [Release view](docs/dashboard.png)

The built-in examples cover **Nilix** and **zpdf**. See [the live policy](examples/projects.toml) for how a monolithic kernel and a PDF library use different release rules. The policies are advisory. Publishing and merging stay with maintainers.

## Install the CLI

For **Apple Silicon macOS** and **x86-64 Linux**, point Homebrew at this repository. The formula installs both `xops` and `xero-ops`. Replace `https://ops.example.org` with the HTTPS origin of your server.

```sh
brew tap xero-team/ops https://github.com/Xero-Team/xero-ops.git
brew install xero-team/ops/xero-ops
xops login --server https://ops.example.org --remember --space personal --open
xops current
xops spaces
xops project list
```

Enter the code from your own terminal at `/cli`. Check the signed-in account, device name and lifetime before approving. The example saves the personal board as your default. Run `xops use ORG` to switch, `xops use personal` to switch back or `xops --space ORG project list` for one command. Use `brew upgrade xero-team/ops/xero-ops` to upgrade.

`--remember` requires version 0.4 or newer on the server. It requests a revocable device login for 30 days by default. Omit it for a temporary login. Revoke a lost device from `/cli` or sign out locally with `xops logout`. Read about [membership rechecks](docs/github.md#remembered-devices) and [workspace selection](docs/planning.md#pair-the-cli). For other platforms, build from source as shown below.

## Try it

Use a current stable Rust toolchain. After compilation the demo is entirely offline. The service rows in the demo are simulated. Its workflow rows are historical public observations.

~~~sh
cargo build --locked --release
./target/release/xero-ops demo
./target/release/xero-ops demo --json
~~~

From the repository root, collect the current public GitHub runs with no GitHub App, admin token or Tailscale account required.

~~~sh
./target/release/xero-ops check --config examples/projects.toml
~~~

The check command returns 0 for all required groups passing, 1 for a known blocker, and 2 for unverified checks or an error. A known blocker takes precedence over missing evidence. A successful demo exits 0 even if its examples contain failures.

## Run the dashboard

Use [GitHub App authentication](docs/github.md) for organization access. Select **Personal** for your own projects or an organization to collaborate with its active members. Release reports show projects owned by your authorized organizations. For a local trial, the following example uses a single account and a long random password. Choose one sign-in provider per process.

The server listens on IPv4 loopback. Keep that listener private and use a dedicated HTTPS hostname or a protected tunnel for remote access.

![The Xero Ops sign-in page](docs/login.png)

~~~sh
mkdir -p secrets
(umask 077 && set -C && openssl rand -hex 32 > secrets/password)
./target/release/xero-ops serve --config examples/projects.toml --user ops --password-file secrets/password
~~~

Open [the sign-in page](http://127.0.0.1:9843/login) in a browser with JavaScript and cookies enabled. Enter `ops` and the generated password. Add `--demo` to run offline. After signing in you can switch projects, inspect evidence, download reports or sign out from the header. Direct links such as `/#Xero-Team/zpdf` preserve the selected project through sign-in.

For an offline preview add `--demo` to the server command. With that option the timeline and board contain sample data. Changes live in memory unless you specify `--workspace`. The CLI can be used from another shell.

~~~sh
export PATH="$PWD/target/release:$PATH"
xero-ops login --server http://127.0.0.1:9843 --open
xero-ops board Nilix
xero-ops plan gantt Nilix --weeks 12
xero-ops project add "Example plan"
xero-ops plan import "Example plan" examples/roadmap.md --section "Next milestone"
~~~

Review the preview and repeat the last command with `--apply` to commit the batch. See [full CLI examples](docs/planning.md).

**Upgrading to 0.3** with GitHub sign-in splits the old workspace by configured repository owner at startup. Back up the file first and review [migration and recovery](docs/planning.md#storage-and-recovery). Upgrade the CLI too. Use `xero-ops spaces` to list your boards and select a workspace with `xero-ops use personal` or `xero-ops use ORG`. For private memberships enable the App’s organization **Members** read permission on each installation and set `direct_memberships = true` in the GitHub configuration.

**Upgrading from 0.1.x** preserves local login when using the same password file. The live workspace defaults to `data/workspace.json`. Back up that file and the release policy separately. Check proxy limits before importing documents. If the address in your browser differs from the local listener, add an explicit `--origin` for that address. See [sessions and proxies](docs/configuration.md#sign-in-and-proxy-configuration) and the Linux [user service template](deploy/xero-ops.service).

| Authenticated route | Output |
|---|---|
| `/` | Project list and expandable evidence |
| `/plans`, `/board`, `/cli` | Planning, GitHub relationships, CLI pairing and revocation |
| `/api/workspace` | GET one board or POST a revisioned edit with the matching board binding |
| `/api/board` | GitHub status and roadmap links with collection timestamps |
| `/api/session` | Current identity, available boards and seconds remaining |
| `/api/report` | Current report, GitHub polling time and collection state |
| `/api/last-good` | Last complete collection, including failing tests if any |
| `/report.md` | Downloadable Markdown report |
| `/health` | 200 after a complete collection, 503 during startup or incomplete collection |

The default GitHub interval is 1,800 seconds. Schedules use UTC. Service observations are refreshed every two minutes. No external assets, telemetry, database or workflow executors are required. The local snapshot may contain internal evidence. Keep its directory private.

## Container

~~~sh
docker build -t xero-ops .
docker run --rm --network none xero-ops demo
~~~

For the live UI on Linux use host networking so the loopback-only listener stays accessible from the host. Run the container as the owner of the mounted password and writable cache directory. On desktop platforms use the native binary.

~~~sh
mkdir -p data
docker run --rm --network host --user "$(id -u):$(id -g)" \
  -v "$PWD/secrets/password:/run/ops-password:ro" -v "$PWD/data:/app/data" \
  xero-ops serve --password-file /run/ops-password
~~~

## Contributing

Run `cargo fmt --check`, `cargo test --locked`, and `cargo clippy --locked --all-targets -- -D warnings`. Check each browser script with `node --check`. Run `cargo build --locked` and `python3 scripts/smoke.py target/debug/xero-ops` to exercise the CLI on loopback. Add a passing case, a failing case and a missing-evidence case when extending a rule. Use public observations or synthetic fixtures and keep private endpoints, credentials and internal project lists outside the repository.
