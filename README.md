# Xero Ops

[![CI](https://github.com/Xero-Team/xero-ops/actions/workflows/ci.yml/badge.svg)](https://github.com/Xero-Team/xero-ops/actions/workflows/ci.yml) · [MIT](LICENSE) · [中文指南](docs/zh-CN.md) · [Configuration](docs/configuration.md)

A read-only release desk for self-hosted teams. Check a specific commit, count consecutive scheduled runs, and keep runtime and recovery evidence separate. Every automated GitHub verdict links to the original run when available.

The built-in examples cover **Nilix** and **zpdf**. See [the live policy](examples/projects.toml) for how a monolithic kernel and a PDF library use different release rules. The policies are advisory. Publishing and merging stay with maintainers.

![Example snapshot of the bilingual release dashboard](docs/dashboard.png)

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

The dashboard has a built-in sign-in page in Chinese and English. It uses one local account with a randomly generated password in an owner-only file. The server listens on IPv4 loopback. Keep that listener private and use a dedicated HTTPS hostname or a protected tunnel for remote access.

![The Xero Ops sign-in page](docs/login.png)

~~~sh
mkdir -p secrets
(umask 077 && set -C && openssl rand -hex 32 > secrets/password)
./target/release/xero-ops serve --config examples/projects.toml --user ops --password-file secrets/password
~~~

Open [the sign-in page](http://127.0.0.1:9843/login) in a browser with JavaScript and cookies enabled. Enter `ops` and the generated password. Add `--demo` to run offline. After signing in you can switch projects, inspect evidence, download reports or sign out from the header. Direct links such as `/#Xero-Team/zpdf` preserve the selected project through sign-in.

**Upgrading from 0.1.0** keeps the username and password file. Sessions replace HTTP Basic for all browser and API access. If the address in your browser differs from the local listener, add an explicit `--origin` for that address. See [sessions and proxies](docs/configuration.md#sign-in-and-proxy-configuration) and the Linux [user service template](deploy/xero-ops.service).

| Authenticated route | Output |
|---|---|
| `/` | Project list and expandable evidence |
| `/api/session` | Signed-in username and seconds remaining |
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

Run `cargo fmt --check`, `cargo test --locked`, `cargo clippy --locked --all-targets -- -D warnings` `node --check assets/app.js` and `node --check assets/login.js`. Add a passing case, a failing case and a missing-evidence case when extending a rule. Use public observations or synthetic fixtures and keep private endpoints, credentials and internal project lists outside the repository.
