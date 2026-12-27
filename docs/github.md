# Organization sign-in with a GitHub App

A single Ops instance accepts either a local account or the web flow for one GitHub App. In GitHub mode the local login endpoint returns 403. Everyone who signs in can read the same reports and edit all projects in that instance. Deploy separate instances if the organizations need isolated data.

![Example member sign-in](github-login.png)

## App registration

1. In the GitHub App settings, preserve existing callbacks and add your exact public callback, such as `https://ops.example.org/auth/github/callback`. Keep the webhook settings unchanged. See [GitHub callback URLs](https://docs.github.com/en/apps/creating-github-apps/registering-a-github-app/about-the-user-authorization-callback-url).
2. Record the App **client ID**. Generate a dedicated **client secret** for this deployment. Store the value in a regular file readable only by the service owner, outside the checkout. The App signing key and webhook secret are unnecessary.
3. Copy [examples/github.toml](../examples/github.toml) to your private configuration directory. Set the exact HTTPS origin without a trailing slash. The secret path is resolved relative to the TOML file. Set the allowed organization logins and numeric IDs. Check each ID with `gh api orgs/OWNER --jq .id`.
4. Start the service with the same HTTPS origin registered as an accepted authority. Remove local password options.

~~~sh
xero-ops serve --config examples/projects.toml \
  --github-config /etc/xero-ops/github.toml \
  --origin https://ops.example.org \
  --workspace data/workspace.json
~~~

If you reuse an App with broader permissions, GitHub can display its existing permissions during authorization. The app name on that screen identifies the service requesting authorization. Choose the **personal GitHub account** that belongs to an allowed organization. Ops uses the grant for identity and membership reads and drops the user token after the check. It does not request the App private key, change App permissions or authorize a terminal on GitHub. Review [the GitHub App web flow](https://docs.github.com/en/apps/creating-github-apps/authenticating-with-a-github-app/generating-a-user-access-token-for-a-github-app) before selecting an App.

## How membership is verified

1. GitHub displays its account picker. Ops reads the authenticated user and accepts only a personal account (GitHub type `User`). The numeric ID and login come from GitHub.
2. Ops checks [active organization memberships](https://docs.github.com/en/rest/orgs/members#list-organization-memberships-for-the-authenticated-user). Both the numeric ID and organization name must match the same allowlist entry.
3. An App grant may return a successful list with no matching organization. After a complete read without conflicting membership evidence, Ops also checks the account’s [public organization memberships](https://docs.github.com/en/rest/orgs/orgs#list-organizations-for-a-user). It applies the same organization ID and name checks, then verifies that the handle still belongs to the authenticated numeric user ID before issuing a session.

A private membership must be visible in the authorized response. If a member is denied, check the selected personal account and accepted invitation, then inspect the App installation and organization member visibility with an admin. Changing the visibility of a person's membership is optional. Ops makes no changes to GitHub permissions. Failed lookups, pending invitations and conflicting IDs cannot be used for entry.

## Session behavior

- Each flow has a random state, a browser-bound cookie and an S256 PKCE challenge. The state expires in ten minutes and is consumed once. An additional registered private origin can finish via a one-use handle valid for 45 seconds. The OAuth code stays on the public callback.
- Each membership lookup reads at most twenty pages of 100 entries. A page with a match ends the search. An incomplete primary scan cannot trigger public verification.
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
