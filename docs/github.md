# Organization sign-in with a GitHub App

A single Ops instance accepts either a local account or the web flow for one GitHub App. In GitHub mode the local login endpoint returns 403. Every GitHub account has a personal board and one shared board per verified organization. Members of a given organization can view and edit the projects on its board. Release reports include projects owned by the signed-in member’s authorized organizations. The local account keeps one board.

![Example member sign-in](github-login.png)

## App registration

1. In the GitHub App settings, preserve existing callbacks and add your exact public callback, such as `https://ops.example.org/auth/github/callback`. Keep the webhook settings unchanged. See [GitHub callback URLs](https://docs.github.com/en/apps/creating-github-apps/registering-a-github-app/about-the-user-authorization-callback-url).
2. Record the App **client ID**. Generate a dedicated **client secret** for this deployment. Store the value in a regular file readable only by the service owner, outside the checkout. The App signing key and webhook secret are unnecessary.
3. Copy [examples/github.toml](../examples/github.toml) to your private configuration directory. Set the exact HTTPS origin without a trailing slash. The secret path is resolved relative to the TOML file. Set the allowed organization logins and numeric IDs. Check each ID with `gh api orgs/OWNER --jq .id`.
4. For private memberships, request **Organization permissions → Members → Read-only** in the App registration. Review the permission delta and accept it in each allowed organization’s installation. The permission can read organization membership information. Ops only asks about the person signing in. No repository selection change or webhook subscription is required. See [GitHub’s permission update process](https://docs.github.com/en/apps/maintaining-github-apps/modifying-a-github-app-registration#changing-the-permissions-of-a-github-app).
5. After approvals, set `direct_memberships = true` **above** `[organizations]` in the TOML file. Keep the first startup’s [backup](planning.md#storage-and-recovery) private.
6. Start the service with the same HTTPS origin registered as an accepted authority. Remove local password options.

~~~sh
xero-ops serve --config examples/projects.toml \
  --github-config /etc/xero-ops/github.toml \
  --origin https://ops.example.org \
  --workspace data/workspace.json
~~~

If you reuse an App with broader permissions, GitHub can display its existing permissions during authorization. The app name on that screen identifies the service requesting authorization. Choose the **personal GitHub account** that belongs to an allowed organization. Ops uses the grant for identity and membership reads and drops the user token after the check. It does not request the App private key, change App permissions or authorize a terminal on GitHub. Review [the GitHub App web flow](https://docs.github.com/en/apps/creating-github-apps/authenticating-with-a-github-app/generating-a-user-access-token-for-a-github-app) before selecting an App.

## How membership is verified

1. GitHub displays its account picker. Ops reads the authenticated user and accepts only a personal account (GitHub type `User`). The numeric ID and login come from GitHub.
2. In direct mode, Ops reads [the authenticated user’s membership](https://docs.github.com/en/rest/orgs/members#get-an-organization-membership-for-the-authenticated-user) for each configured organization (up to 20). It checks the returned user ID and login against the authenticated account as well as the organization ID and name against the allowlist. Only an active membership grants access. Private membership visibility can remain unchanged.
3. A missing or forbidden membership grants no access to that board. A separate confirmed membership can still grant access to its own board. Other provider failures stop the sign-in attempt. A pending invitation cannot grant access.
4. Existing deployments with the setting omitted or false use the [active membership list](https://docs.github.com/en/rest/orgs/members#list-organization-memberships-for-the-authenticated-user). If a complete read has no matches or conflicting records, Ops checks [public memberships](https://docs.github.com/en/rest/orgs/orgs#list-organizations-for-a-user) and rechecks the numeric user ID before issuing a session. Upgrade all installations and enable direct mode to avoid relying on public membership records.

If sign-in fails, confirm the account and invitation state, the installation’s **Members** permission and the numeric organization IDs. Try a fresh login after any changes.

## Session behavior

- Each flow has a random state, a browser-bound cookie and an S256 PKCE challenge. The state expires in ten minutes and is consumed once. An additional registered private origin can finish via a one-use handle valid for 45 seconds. The OAuth code stays on the public callback.
- Legacy list mode reads up to twenty pages of 100 entries per lookup. The scan ends when it has found all configured organizations or reached the last page. An incomplete primary scan cannot trigger public verification.
- Membership is checked at sign-in. An existing session can survive removal from an organization for up to one hour. Restart the process to revoke all sessions immediately. Changing the secret file also requires a restart.
- The CLI pairs through a separate five-minute code and receives an origin-bound Ops session. It cannot approve other terminals or outlive the authorizing session's original expiry. Browser and CLI logout are independent. Run `xero-ops logout` on each paired terminal.
- Validate a membership change with a new sign-in.

## Proxy settings

Use a dedicated host with TLS. Keep proxy and application clocks correct. Preserve Host and Origin, strip authorization headers, disable caching and avoid recording callback query strings or request bodies. The following excerpts belong in the same TLS server. Choose rate limits for your deployment. Declare request zones at the Nginx HTTP level if using `limit_req`.

~~~nginx
client_max_body_size 2k;
proxy_http_version 1.1;
proxy_set_header Host $http_host;
proxy_set_header Connection "";
proxy_set_header Authorization "";
proxy_read_timeout 25s;
proxy_cache off;
location = /api/workspace {
    client_max_body_size 256k;
    client_body_buffer_size 256k;
    proxy_pass http://127.0.0.1:9843;
}
location = /auth/github/callback {
    access_log off;
    proxy_pass http://127.0.0.1:9843;
}
location = /auth/github/complete {
    access_log off;
    proxy_pass http://127.0.0.1:9843;
}
location / {
    proxy_pass http://127.0.0.1:9843;
}
~~~

Rate-limit sign-in and pairing starts. Allow one pending terminal to poll `/api/cli/finish` every two seconds. Apply equivalent log redaction to any upstream CDN or proxy.

Check `/api/auth/config` for the intended provider and organization names. An anonymous visit to `/board` should redirect to `/login?view=board`. An anonymous API request should return 401. Finally, verify a real organization account can complete login and open the maintained workspace. A working authorization redirect alone cannot verify the secret or membership response.
