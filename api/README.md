# GraphQL API server for SESLogin

> **First-time setup — including AWS access and secrets — is in
> [DEVELOPMENT.md](../DEVELOPMENT.md).** This file covers API-specific details.

> ⚠️ **Check which database you're on.** `.env` sets `DB_PREFIX=seslogin_test`, so by default
> the dev server and local scripts use the `seslogin_test_*` tables — an out-of-date partial
> snapshot of production. If you have switched to `DB_PREFIX=seslogin_prod` you are operating
> on **live production member data**: prefer dry-runs, avoid destructive mutations, and
> double-check `DB_PREFIX` before running anything that writes.

Prerequisites: Rust via [rustup](https://rustup.rs) (the exact version is pinned in
`rust-toolchain.toml`) and AWS credentials via the `seslogin` SSO profile —
`aws sso login --profile seslogin`. See [DEVELOPMENT.md](../DEVELOPMENT.md) for how to set
that profile up.

Then: `RUST_LOG=info cargo run --bin poem`

## Run tests

```
cargo test
```

## Run dev API server

```
RUST_LOG=info cargo run --bin poem
```

Listens on port 8000.

Add `--enable-mutations` to allow writes.

### Bypassing auth for local testing

For driving the web UI locally without logging in (e.g. automated testing or
screenshots), the `poem` server can bypass token verification and treat **every**
request as a fixed caller. Pass exactly one of:

```bash
# Act as a kiosk/session — provide a session record id
RUST_LOG=info cargo run --bin poem -- --enable-mutations --dev-auth-session <SESSION_ID>

# Act as a user — provide a user record id or email
RUST_LOG=info cargo run --bin poem -- --enable-mutations --dev-auth-user <USER_ID_OR_EMAIL>
```

With either flag set, the `Authorization` header is ignored and no token is
needed from the browser. The impersonated caller keeps its real permissions
(`is_super`, `location_grants`, `location_read_only_grants`, session location), so authorization still applies
normally. If the given record isn't found (or the session is inactive), requests
return `401`.

> ⚠️ Dev only. This lives solely in the `poem` binary — it is **not** available in
> the deployed Lambda — and the server logs a loud warning at startup when it's
> enabled. Under the default `DB_PREFIX=seslogin_test` you are impersonating a caller in the
> dev snapshot; if you have switched to `DB_PREFIX=seslogin_prod` you are impersonating a
> **real** caller against live production data, and `--enable-mutations` means writes hit
> prod. Only impersonate records you own, and prefer read-only testing.

### Injecting resolver errors

To exercise the frontend's GraphQL error handling, `SESLOGIN_FORCE_FIELD_ERRORS`
makes a specific field resolution fail on demand:

```bash
# Fail exactly this row's person lookup — copy the path straight out of a previous
# run's "injecting error at ..." log line, or a real resolver error's `path`
SESLOGIN_FORCE_FIELD_ERRORS='location.periods.edges.1.node.person' \
  RUST_LOG=info cargo run --bin poem -- --enable-mutations

# Fail ~5% of every row's person lookup, and only the first 1 of them
SESLOGIN_FORCE_FIELD_ERRORS='location.periods.edges.*.node.person@0.05' \
  SESLOGIN_FORCE_FIELD_ERRORS_BUDGET=1 \
  RUST_LOG=info cargo run --bin poem -- --enable-mutations
```

Each target is an exact GraphQL response path, comma-separated — the same dotted
shape (`field.field.<index>.field...`) a real resolver error's `path` carries. A `*`
segment matches any single segment at that position (typically an array index), for
targeting a field across every row instead of one specific one; pair it with
`@<rate>` (a probability in `0.0..=1.0`, default `1.0`) to fail roughly that fraction
of matches. A rate on an exact, non-wildcarded path just makes that one path always
or never fire — not something you can tune from the outside — so leave it off there.

The failure is raised from an async-graphql extension, which is indistinguishable
from the resolver itself returning `Err` — so async-graphql applies its normal
null-propagation. That is what makes this useful:

- A **nullable** target (`...node.person`, `...node.category`) produces a _partial_
  response: HTTP 200, `data` populated, plus an `errors` entry. This is the case
  clients tend to mishandle, and it is otherwise hard to provoke.
- A **non-null** target (`...node.location`) propagates up to the nearest nullable
  ancestor, usually collapsing the whole response to `data: null`.

Two details worth knowing:

- **Failures are deterministic.** With a `*` in the path, the rate is decided by
  hashing each matched row's own full response path, so the _same_ rows fail on every
  refetch. A random rate would make retry behaviour untestable — you couldn't tell a
  fix from a lucky reroll.
- **`_BUDGET` caps total injections** for the life of the process. Set it to `1` and
  the first attempt fails while a retry succeeds, which is how you verify that a
  "try again" path actually refetches.

> ⚠️ Dev only, and structurally so: the module is behind `#[cfg(debug_assertions)]`,
> and every deployed Lambda is a release build, so the code is absent from them rather
> than merely disabled. The server logs a loud warning at startup when injection is
> active.

## Database consistency check

`db-check` walks the database, confirms every record hydrates, and resolves every
reference to another record. The handler is opened read-only, so it cannot write — there
is deliberately no `--dry-run` flag.

```bash
DB_PREFIX=seslogin_test cargo run --bin db-check --                    # last 90 days
DB_PREFIX=seslogin_test cargo run --bin db-check -- --scope global     # global tables only
DB_PREFIX=seslogin_test cargo run --bin db-check -- --location-id L1   # one location
DB_PREFIX=seslogin_test cargo run --bin db-check -- --all-periods --deep-scan
DB_PREFIX=seslogin_test cargo run --bin db-check -- --format json | jq '.stats'
```

Period window (mutually exclusive): `--days N` (default 90), `--since YYYY-MM-DD`
(Sydney local midnight), `--all-periods`, `--skip-periods`.

`--deep-scan` additionally scans the `person` and `period` tables. Every other read goes
through an index, so it can only return rows whose index key is present and well-formed —
a person with a malformed `location_id`, or a soft-deleted period (both `location_open`
and `location_live` are REMOVEd on delete) are invisible without it. Expensive: those are
the two largest tables.

Opt-in check groups, each costing a query per record:

- `--check-operational` — business judgement rather than corruption: stuck-open periods
  (see `--stuck-open-days`, default 7), implausible timestamps, expired session keys.
- `--check-uniqueness` — probes the user email index for rot (an entry that no longer
  resolves to its owning row), and checks that each enrolled kiosk's `kiosk_key` row names
  its session. The always-on duplicate scan finds two rows sharing a value; this finds the
  index disagreeing with the table.
- `--check-person-uniqueness` — the same probes per member. Separate from
  `--check-uniqueness` because it is two queries per member across every location.
- `--check-nitc-reverse` — cross-checks NITC event assignment against
  `nitc_event_id-index`, the one path that observes soft-deleted periods without a scan.

`--skip-webauthn` turns off the per-user credential back-reference check, which is on by
default.

Exit codes: `0` nothing at or above `--fail-on` (default `error`), `1` something was, `2`
the run itself failed. `--min-severity` filters what is printed and is independent of
`--fail-on`, so a run can print only errors while still failing on warnings.

Every report ends with a "Not verified by this run" list. Read it before treating a clean
report as proof: a default run does not scan for orphans, only covers 90 days of periods,
and never touches the transient TTL'd tables (`login_code`, `webauthn_state`,
`ephemeral_state`).

The `seslogin-checker` Lambda runs it every day at 06:00 Sydney with the default settings,
after its other checks, and sends a `database check findings` SNS alert listing anything
that is a warning or worse (at most 10 of each kind).

## OAuth authorization server

`poem`/`poem-local` also serve a small OAuth 2.1 + PKCE authorization server —
the plumbing an AI client (Claude Code, a claude.ai connector, …) or one of
SESLogin's own apps uses to get a token that acts as a specific user, with
exactly their permissions. It's laid out per the MCP authorization spec (see
`oauth.rs`'s module docs):

- `GET /.well-known/oauth-authorization-server` — RFC 8414 metadata.
- `POST /oauth/register` — RFC 7591 dynamic client registration. Public
  clients only (`token_endpoint_auth_method: "none"`); nothing is stored
  server-side — the returned `client_id` is a self-verifying, HMAC-signed blob
  (see `oauth::encode_client_id`/`decode_client_id`).
- `POST /oauth/token` — RFC 6749 §3.2 token endpoint, form-encoded. Handles
  the `authorization_code` grant (PKCE S256 required) and `refresh_token`
  rotation (OAuth 2.1 reuse detection: presenting an already-rotated refresh
  token revokes the whole grant).

**Clients.** There are two kinds (`oauth_clients.rs`), and which resource a
grant is bound to depends on which:

- **Dynamic** clients come from `POST /oauth/register`. Anyone can mint one,
  so their name is unverified and they are **MCP-only**: the token endpoint
  grants them `<API base>/mcp` and refuses any other `resource`
  (`invalid_target`).
- **Static** clients are SESLogin's own apps, listed in
  `oauth_clients::STATIC_CLIENTS`. Today that is Tally (`client_id` `tally`,
  public/PKCE, redirect `tally://oauth/callback`, resource `/graphql`). Each
  gets only the resource paths listed for it, appended to the API base; with
  no `resource` it gets the first. Redirect URIs are matched exactly and are
  not run through `validate_redirect_uri`, which is the only reason a custom
  scheme like `tally://` works — dynamic registration still requires
  `https://` or loopback `http://`. Static ids contain no `.`, so they can
  never collide with a dynamic id (`<payload>.<sig>`).

  **Expo Go development redirects.** A static client may also list
  `dev_expo_redirect_paths` (Tally: `/--/oauth/callback`), so a developer can
  sign in from Expo Go with `exp://<their LAN IP>:<port>/--/oauth/callback`,
  including against prod. Because whoever runs the Expo server at that address
  receives the code, it is fenced in (`oauth_clients::is_dev_expo_redirect`):
  only a user with `isDev` (set by a super user on the user's edit page) can
  see or approve one, so a phishing link with an `exp://` redirect fails for
  everyone else; the host must be loopback, RFC 1918 or link-local IPv4 (no
  public hosts, no `*.exp.direct` tunnels); the port, path and absence of a
  query/fragment are checked; and dynamic clients never get one. The consent
  page warns that it is a development build and names `ip:port`
  (`isDevelopmentBuild`), and Connected apps shows the IP rather than
  "SESLogin app".

  **Adding a static client** is a PR editing `STATIC_CLIENTS`: a new id with
  no `.`, the app's name, its exact redirect URIs, and its resource paths
  (`base_url::GRAPHQL_RESOURCE_PATH` and/or `MCP_RESOURCE_PATH`). The unit
  test over the list checks the shape. A static client listed for `/graphql`
  gets the whole site API as the user, so only list first-party apps there.
  A custom scheme can be claimed by any app on the device; PKCE stops a stolen
  code being redeemed, but not an impostor app starting its own flow, which is
  why the consent page still tells the user to approve only a sign-in they
  started.

  **Member sign-in clients.** A static client with `member_sign_in` (Tally)
  never uses the consent screen — `oauthAuthorizationRequest` and
  `approveOauthAuthorization` refuse it — and its grants always name a member;
  see "Tally sign-in" below. The token endpoint refuses a code naming a member
  for any other client, and one naming none for a member sign-in client.

`oauthAuthorizationRequest.isFirstParty` and `OAuthGrant.isFirstParty` say
whether the client is static; the consent page and Connected apps name such
an app as SESLogin's own instead of showing its custom scheme's meaningless
redirect "host".

**Using a token.** A grant works only on the endpoint its `resource` names,
matched exactly by `oauth::verify_access_token`: `POST /mcp` expects
`<API base>/mcp`, and the GraphQL endpoint (`auth::verify_token`) expects
`<API base>/graphql`. Both derive that from `base_url::api_resource`, so
behind CloudFront `API_BASE_URL` decides it and elsewhere the `Host` header
does. Locally GraphQL is served at `http://localhost:8000/`, but the resource
is still `http://localhost:8000/graphql`: it's an identifier, not a route.
`slrt_` refresh tokens are accepted only by `/oauth/token`.

**Credentials a grant can't mint.** A caller authenticated with an `slat_`
token (`AuthInfo::User { grant_id: Some(_), .. }`) is refused, by
`graphql::auth::require_not_oauth_grant`, anything that would hand out a
credential outliving or escaping the grant: `createApiToken`,
`beginPasskeyRegistration`/`finishPasskeyRegistration`,
`approveOauthAuthorization`, and `bindKioskDevice` (which binds a kiosk key to a
location). Revoking, deleting and renaming stay allowed:
they are within the user's own permissions. This applies to MCP and GraphQL
grants alike. Writes through either are audited with
`actor_via = oauth_grant:<id>`.

The consent screen a user approves/denies from is a web page
(`/admin/oauth/authorize`), backed by the `oauthAuthorizationRequest` query and
`approveOauthAuthorization` mutation — ordinary GraphQL, guarded like anything
else (`AuthRequirement::User`).

All three HTTP endpoints are implemented in `oauth_http.rs` as plain
`(app, method, path, headers, body) -> HttpReply` functions with no
framework dependency, so `server.rs` (poem) and `bin/lambda/handler.rs` (raw
`lambda_http`) each wrap them in a few lines rather than sharing a framework.

Config: `API_BASE_URL` (optional) fixes the issuer/endpoint URLs instead of
deriving them from the request's `Host` header — set it if the server sits
behind something that changes the host a client sees. The
`authorization_endpoint` metadata is on the issuer's origin too
(`<issuer>/admin/oauth/authorize`): deployed, the same CloudFront distribution
serves the web app, so a client always lands on its own environment's consent
page. It deliberately isn't `WEB_BASE_URL`, which preprod and qa point at prod.
Locally `poem` redirects `/admin/oauth/authorize` and `/tally/sign-in` to the
same path on `base_url::web_base_url()` (the web dev server).

### Tally sign-in

Members sign in to Tally without a user record (`tally_sign_in.rs`). It is its
own flow, so it can never yield an admin session: the app opens
`<WEB_BASE_URL>/tally/sign-in` with an ordinary authorization request
(`client_id`, `redirect_uri`, PKCE `code_challenge`, `state`), the page asks
for an email, and the emailed 6-digit code is redeemed straight for an OAuth
authorization code — no `slu_` token is ever issued. The page also takes a
passkey instead of the code (below). Four unauthenticated GraphQL fields back
it, plus `beginPasskeyLogin`, shared with the admin login:

- `tallySignInRequest(clientId, redirectUri)` checks the link: a member sign-in
  client and one of its exact redirects (or an Expo Go development redirect,
  flagged `isDevelopmentBuild`).
- `requestTallySignInCode(email, turnstileToken)` emails a code (Turnstile
  required, at most one per 30 seconds, valid 10 minutes, five guesses), but
  only if the email can sign in. It answers `true` either way.
- `completeTallySignIn(email, code, request)` redeems the code and returns the
  app's redirect URL with `code` and `state`. A wrong, expired or used-up code
  fails the same way. A development build needs the user signing in alongside
  to be a developer (`isDev`).
- `completeTallyPasskeySignIn(challengeId, credentialJson, request)` verifies a
  passkey assertion for a `beginPasskeyLogin` challenge (single use, whatever
  the outcome) and returns the redirect URL the same way. An unknown passkey,
  a bad signature or an expired challenge fails with "That passkey wasn't
  recognised"; a passkey whose owner signs in as nobody, with a message saying
  the account isn't linked to an SES member.

Who an email signs in as (`tally_sign_in::identify`): exactly one live member with
that email (compared trimmed and lowercased, through the person table's
`email_key-index`), plus the enabled user with that email if there is one;
otherwise nobody — a user with no member, or an email several members share.
A disabled user counts as no user. The grant names the member and that user,
and resolves fresh on every use to `AuthInfo::Member` (see CLAUDE.md), so the
member's units are every unit they belong to (primary or secondary) plus that user's units.

**Passkeys.** Every deployed environment's relying party is `seslogin.com`,
and the sign-in page is on the site's own origin, so a passkey a user added on
the admin site works here too. The page has a "Sign in with a passkey" button
and also offers saved passkeys on the email field (conditional mediation). A
passkey signs in as its owner (`tally_sign_in::identify_passkey_owner`):

- a user's passkey as `identify` would for the user's email (`identify_user`),
  skipping the lookup by email, and as nobody once the user is disabled: a
  passkey proves the user, not the inbox;
- a member's own passkey as that member while they are live, alongside the user
  their email signs in with, if it still signs in as them.

The admin login (`finishPasskeyLogin`) refuses a member's passkey with a
`FORBIDDEN` error saying it is for Tally. Both finish mutations verify through
`passkey::verify_login`; both registrations go through
`passkey::start_registration`/`finish_registration`, and a member's passkey
has its own user handle (`passkey::user_handle`).

**Saving a passkey after a code.** The page redeems a code with
`redeemTallySignInCode(email, code, request, canSavePasskey)`, passing whether
the device has a platform authenticator and "Not now" hasn't been chosen for
that email on it in the last 30 days. When it can, and the person has no
passkey yet (the user's or the member's), the answer is a `passkeyTicket`
instead of the `redirectUrl`: a single-use, 10-minute `ephemeral_state` row
(kind `tally_signin`, stored by hash) holding who signed in and the request.
The page offers "Save a passkey" (`beginTallyPasskeyRegistration(ticket)`, then
`finishTallyPasskeyRegistration(ticket, challengeId, credentialJson)`, whose
challenge is bound to that ticket) or "Not now", and either way exchanges the
ticket with `continueTallySignIn(ticket)`, which re-checks the member is live
and the user enabled, then mints the authorization code (so it can't expire
while they decide). The passkey is the user's when a user signed in alongside
the member, so it works on the admin site too — an email code to that inbox
already signs in there, so this hands out nothing new — and the member's
otherwise. It is called "Saved at Tally sign-in". `completeTallySignIn` still
works, for a page loaded before the offer existed.

**Managing passkeys in Tally.** Tally's settings list the passkeys that sign the
member in (`TallyViewer.passkeys`: the member's own and the riding-along user's,
newest first, each with `signsInToSeslogin` true for the user's, which work on
the admin site too) and rename or delete them (`renameTallyPasskey(id, name)`,
name trimmed, 1–100 characters; `deleteTallyPasskey(id)`). Tally members only
(`graphql/tally_passkeys.rs`); anyone else's passkey is `NOT_FOUND`, like a
missing one. Both writes are audited, as every passkey write is.

Adding one happens in a browser, since a passkey belongs to the site's relying
party, not the app. `startTallyPasskeySetup` (Tally members only) returns a
single-use ticket: an `ephemeral_state` row (kind `tally_addpk`, stored by
hash, 10 minutes) naming the member and their grant. Tally opens
`/tally/passkey#<ticket>` on its SESLogin site (the fragment never reaches a
server). The page first proves an inbox: `sendTallyPasskeySetupCode(ticket,
email)` emails an ordinary Tally sign-in code (same `login_code` table, limits
and expiry), but only if that email signs in as the ticket's member, answering
`true` either way. `verifyTallyPasskeySetupCode(ticket, email, code)` redeems it
and marks the ticket confirmed. Only then do `beginTallyPasskeySetup(ticket)` and
`finishTallyPasskeySetup(ticket, challengeId, credentialJson)` work (`BAD_REQUEST`
before). Finishing uses the ticket up and returns the grant's redirect URI with
`passkey=saved`, which sends the browser back to the app. The ticket is refused
(`BAD_REQUEST`) once expired, used, or its member or grant is gone, so revoking
a sign-in also kills a ticket it asked for.

The passkey, called "Added in Tally", is the **user's** when the confirmed
email is an enabled SESLogin user's (it then signs in to the admin site too),
and the **member's** own otherwise. That is the same rule as saving one after a
sign-in code: the code proves the inbox, and a code to that inbox already signs
in to the admin site, so the Tally grant alone never mints a credential.

**App Store review.** `TALLY_REVIEW_SIGN_IN=<email>:<6 digits>` makes that one
email always be sent that code instead of a random one, so a reviewer can sign
in without the inbox. It is set on the prod and test APIs, to the same value
(`var.tally_review_sign_in` in the git-ignored `terraform.tfvars`), and both
databases hold the review account; preprod and qa leave it unset. The code
still expires, is used up and allows five guesses like any other, and a
request still has to send it first. It is a secret, never
committed, because the repository is public. Each successful sign-in as that
email is reported by email (member, time and client IP, never the code) to
`TALLY_REVIEW_NOTIFY_TO`, so a leaked code is noticed; unset or blank sends none.

Codes share the admin login's `login_code` table. That is safe: a code proves
the inbox is theirs whichever flow sent it, and redeeming one here yields only
a Tally grant. A Tally request does replace a pending admin code for the same
email, and the 30-second limit is shared.

Locally (`make dev-local`) the seeded members have emails
(`alice@seslogin.test`, `bob@seslogin.test`, `crossunit@seslogin.test`), Turnstile is off (`local/local.env`), and the
code is in the API log (and in `MOCK_MAIL_DIR`, if you set it).
`testunit@seslogin.test` is a user with no member, so it is refused.

### Tally assertion

The Tally app (https://tally.sdunster.com) can get a member token without the
browser flow above. It signs a two-minute ES256 JWT with an AWS KMS key, vouching
for an inbox it verified with a code, and posts it to `/oauth/token` with
`grant_type=urn:ietf:params:oauth:grant-type:jwt-bearer`, `assertion`,
`client_id=tally` and optionally `scope=tally_sign_in` and `resource`
(`tally_assertion.rs`, `oauth_http::token_jwt_bearer`). The member is found by
the email in it, as `tally_sign_in::identify` does, so it is for members on
their SES service email. The reply is a `tally_sign_in` token (self sign-in
only, `graphql/scope.rs`), for the member alone, with no refresh token and an
hour to live. Every problem with the assertion is `invalid_grant`, described
only as "Invalid assertion"; the reason is in the log (`tally assertion: ...`).
Each `jti` works once (`ephemeral_state`, see SCHEMA.md).

Configuration, all three required (`var.tally_assertion_*` in `infra/`):
`TALLY_ASSERTION_KEYS` (JSON `[{"kid","spki"}]`, `spki` the base64 DER public
key, as Tally's terraform outputs it), `TALLY_ASSERTION_ISSUER` and
`TALLY_ASSERTION_EMAIL_DOMAINS` (comma-separated, matched exactly). Any blank
turns the grant off (`unsupported_grant_type`), which is the kill switch;
removing a key from the list retires it.

### Connected apps (list + revoke)

Once a user has approved a client, `User.oauthGrants` (guarded the same way as
`user(id)` — the user themselves, or a super user) lists their authorized
grants: client name, redirect host, `isFirstParty`, scope, created/last-used timestamps, and
`refreshExpiresAt` (when the grant goes dead if never used again). Token
hashes and the client id are never exposed. Expired grants are filtered out
client-side, since DynamoDB's TTL deletion lags real expiry.

`revokeOauthGrant(id)` deletes a grant outright — the caller's own, or (for a
super user) anyone's; anything else fails the same "not found" way a missing
grant would, so a caller can't probe for other users' grant IDs. There is no
"revoke on disable": disabling a user already blocks every credential kind
via `fetch_update_user_auth_info`, and re-enabling should restore access the
same way it does for other token types, rather than forcing every connected
app to be reconnected.

The web page is `/admin/settings/connected-apps` (linked from the Settings
submenu, beside Passkeys); a super user also sees and can revoke another
user's grants from that user's edit page.

### Tally sign-ins (list + sign out)

Tally's settings list the devices a member is signed in on and can sign any of
them out (`graphql/tally_sign_ins.rs`, Tally members only). Each Tally sign-in is
its own grant, so one per device. `TallyViewer.signIns` lists the live grants
naming the member (`oauth_grant`'s `person_id-index`) plus, when a user signed in
alongside them, that user's grants that name a member (Tally ones, through
`user_id-index`; that also covers a user since linked to another member). The
user's connected apps (MCP clients) aren't listed, since those are managed here
on the admin site. Each entry has `clientName`, `createdAt`, `lastUsedAt`,
`refreshExpiresAt` and `isCurrent` (the grant making the request), with this
device first, then most recently used. `revokeTallySignIn(id)` deletes the
grant, this device's included, and returns its ID. Anyone else's grant, a
connected app, or one past its expiry is `NOT_FOUND`.

## MCP interface

`poem`/`poem-local` also serve an [MCP](https://modelcontextprotocol.io)
endpoint at `POST <API base>/mcp` — the "Streamable HTTP" transport, run
stateless with plain JSON responses (no `Mcp-Session-Id`, no SSE; Lambda can't
hold sessions). It lets an AI client (Claude Code, a claude.ai custom
connector, Cursor, …) work with SESLogin on your behalf, acting **as
you, with exactly your permissions** — see `mcp/mod.rs`'s module docs for why this
is a small hand-rolled JSON-RPC 2.0 dispatcher rather than the `rmcp` crate,
and for how every tool call still goes through the same GraphQL guards the
admin UI does.

**Connecting:**

- **Claude Code**: `claude mcp add --transport http seslogin <API base>/mcp`
  — it discovers the OAuth metadata, opens the consent page
  (`/admin/oauth/authorize`) in your browser, and stores the resulting token.
- **claude.ai**: add it as a custom connector with the URL `<API base>/mcp`.
- Any other MCP client that supports the authorization spec's discovery flow
  (RFC 9728 protected-resource metadata → RFC 8414 AS metadata → RFC 7591
  dynamic client registration → the consent page → the token endpoint) works
  the same way; see "OAuth authorization server" above for those endpoints.

**`<API base>` per environment:** `https://test.seslogin.com`,
`https://qa.seslogin.com`, `https://preprod.seslogin.com` and
`https://seslogin.com` (prod), so the MCP URL
is e.g. `https://seslogin.com/mcp`. CloudFront routes `/mcp`, `/oauth/*` and
`/.well-known/oauth-*` to the API Lambda (as it does `/graphql`), and adds CORS
headers for browser-based MCP clients through a response headers policy
(`infra/web_test.tf`, `infra/web_qa.tf`, `infra/web_preprod.tf`,
`infra/web_prod.tf`). The handler
answers `OPTIONS` on those paths with a bare `204`
(`oauth_http::is_cors_preflight_path`). `API_BASE_URL` is set on all four
because CloudFront doesn't forward `Host`. Prod is also served at
`new.seslogin.com`, but the advertised MCP host is the apex: use
`https://seslogin.com/mcp`. Each Lambda's raw Function URL still works, with its
own CORS config allowing only the site origin.

QA, preprod and prod share a database and secrets, so an MCP client connected
to any of them acts on **live production users** with the connecting user's permissions.
Test runs against the `seslogin_test` tables, a snapshot that still holds real
member data.

**Auth:** only an OAuth `slat_` access token audience-bound to `<API
base>/mcp` is accepted — which only dynamically registered clients can get. An
`slu_` user token, a JWT, or an `slat_` token bound to `/graphql` (a static
client's) is rejected here, just as an `/mcp`-bound token is rejected on the
GraphQL endpoint; see "Using a token" above. A
missing or invalid token gets a `401` carrying `WWW-Authenticate: Bearer
resource_metadata="<API base>/.well-known/oauth-protected-resource/mcp"`, per
the MCP authorization spec's discovery flow.

**Tools:**

| tool                                                            | what it does                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| --------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `whoami`                                                        | Who you're authenticated as: id, email, `isSuper`, the locations you can access, and your own settings (`emailSummaryLocationIds`, `disaggregateVirtualPeriods`).                                                                                                                                                                                                                                                                                                                            |
| `list_users`                                                    | List every admin user. Super user only.                                                                                                                                                                                                                                                                                                                                                                                                                                                      |
| `get_user`                                                      | Look up one user by id. A non-super caller may only look up themselves.                                                                                                                                                                                                                                                                                                                                                                                                                      |
| `create_user`                                                   | Create a user (email, `isSuper`, `locationGrants`, optional `readOnlyLocationGrants`). Super user only.                                                                                                                                                                                                                                                                                                                                                                                      |
| `update_user`                                                   | Change a user's email/`isSuper`/`isDev`/`locationGrants`/`readOnlyLocationGrants`; omitted fields keep their current value. Never touches `enabled`. Super user only.                                                                                                                                                                                                                                                                                                                        |
| `disable_user` / `enable_user`                                  | Flip `enabled` — SESLogin has no user delete, only disable. Super user only.                                                                                                                                                                                                                                                                                                                                                                                                                 |
| `list_locations`                                                | The locations you can access (id, name, `enabled`, `viewerCanEdit`, `nitcEnabled`, `lastSuccessfulMemberSync`): every enabled one for a super user, otherwise your Admin and Read only grants. Start here for location ids.                                                                                                                                                                                                                                                                  |
| `get_location`                                                  | One location's details (adds NITC and SES headquarters settings, created/updated). Needs a grant for it.                                                                                                                                                                                                                                                                                                                                                                                     |
| `list_members`                                                  | A location's active members, optionally filtered by `query` (case-insensitive substring of first/last/full name or member number). Deleted members are never listed. Each carries `syncManaged` (`sesApiPersonId` set). Admin, Read only or super user.                                                                                                                                                                                                                                      |
| `get_member`                                                    | One member, with their `lastPeriod`. Needs a grant for their location.                                                                                                                                                                                                                                                                                                                                                                                                                       |
| `find_member_by_number`                                         | As `get_member`, looked up by member number. "Not found" and "no grant" give the same error.                                                                                                                                                                                                                                                                                                                                                                                                 |
| `create_member` / `update_member` / `delete_member`             | Manage members. `update_member` changes only the fields passed. Admin (or super user) only; Read only is refused. Members owned by member sync (`syncManaged`) can be changed but the next sync may undo it, and the admin site doesn't offer it.                                                                                                                                                                                                                                            |
| `sync_members`                                                  | Queue a member sync for a location. Admin (or super user) only.                                                                                                                                                                                                                                                                                                                                                                                                                              |
| `list_categories` / `get_category`                              | The activity categories a period is filed under (name, `enabled`, `isVirtual`, NITC group, kiosk `groupName` / `shortName` / `icon`). Disabled ones are left out of the list unless `includeDisabled`. Global, so any signed-in user.                                                                                                                                                                                                                                                        |
| `list_periods`                                                  | A location's activity periods, newest first, with member name/number (or `guestName`), category, comment and sign-in/out kiosk names. `onlyActive` is who is signed in now (the Current page); `start` and `end` (together) select by when a period started; `categoryIds`, `first` and `after` filter and page. This also covers the Reports page's export. Admin, Read only or super user.                                                                                                 |
| `list_member_periods`                                           | One member's periods, same shape and paging, optionally by `categoryIds`. Needs a grant for the member's location.                                                                                                                                                                                                                                                                                                                                                                           |
| `get_period`                                                    | One period. Needs a grant for its location.                                                                                                                                                                                                                                                                                                                                                                                                                                                  |
| `create_period`                                                 | Add a finished period for a member (member, location, category, start, end, optional comment). Admin (or super user) only.                                                                                                                                                                                                                                                                                                                                                                   |
| `update_period`                                                 | Change times, comment and category (member periods, via `updatePeriodTimeCategory`) or guest name (guest periods, via `updateGuestPeriod`), as the admin edit page does. Only passed fields change; `comment: null` clears it, leaving it out keeps it. Admin (or super user) only.                                                                                                                                                                                                          |
| `delete_period`                                                 | Delete a period. Admin (or super user) only.                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| `send_period_edit_link`                                         | Email the member a link to correct a period. Sends real email; subject to a reminder cooldown; guests can't be sent one. Admin (or super user) only.                                                                                                                                                                                                                                                                                                                                         |
| `get_dashboard`                                                 | The admin Home page for a location: member and check-in counts (24h / 7d / 30d, with the virtual split), total and average durations, kiosk counts, last member sync, the 7 daily buckets and the top categories. `asOf` moves the windows. Durations are seconds; the daily buckets are UTC days. Admin, Read only or super user.                                                                                                                                                           |
| `summarize_activity`                                            | Time per member / category over a range, grouped by `groupBy`: `member`, `category`, `member_category`, `category_member`, `day_category_member` or `day_member` (the Totals, Breakdown, Daily breakdown and Heatmap pages). `start`/`end` select by when a period started. `categoryIds` is accepted only by `member` and `day_member`; other groupings reject it. Durations are seconds (completed periods only); a day's `date` is a Sydney `YYYY-MM-DD`. Admin, Read only or super user. |
| `members_last_seen`                                             | Each active member of a location with when they were last seen (end of their latest period, or its start if still open, at any location; null if never) and `secondsAgo`; `sort` by `recent`, `least_recent` or `alphabetical` (the Last seen page). Admin, Read only or super user.                                                                                                                                                                                                         |
| `list_kiosks`                                                   | A location's kiosks, most recent contact first: name, `lastContact`, client version, `keyFingerprint`, `keyExpiresAt`, `reactivatable`, `config` and the kiosk's self-reported `clientInfo`, plus `offlineAlert` for Admins. `keyReleasedAt` set marks a replaced leftover that no longer works. Admin, Read only or super user.                                                                                                                                                             |
| `get_kiosk`                                                     | One kiosk, same shape. Needs a grant for its location.                                                                                                                                                                                                                                                                                                                                                                                                                                       |
| `update_kiosk`                                                  | Change `name` or `config` (a JSON object that replaces the whole config); only passed fields change. Admin (or super user) only.                                                                                                                                                                                                                                                                                                                                                             |
| `update_kiosk_offline_alert`                                    | Turn a kiosk's offline alert emails on or off, set `afterSeconds` (one of its `offlineAlert.thresholdOptions`) and `userIds` (replaces the list); only passed fields change. Admin (or super user) only.                                                                                                                                                                                                                                                                                     |
| `list_location_users`                                           | The enabled users with Admin or Read only access to a location, for choosing who to email about its kiosks. Admin (or super user) only.                                                                                                                                                                                                                                                                                                                                                      |
| `delete_kiosk`                                                  | Delete a kiosk (the device must be set up again by QR code). Also how to remove a replaced leftover. Admin (or super user) only.                                                                                                                                                                                                                                                                                                                                                             |
| `create_category` / `update_category`                           | Add or change an activity category (`name`, `isVirtual`, `enabled`, NITC group and participant type, kiosk display `groupName` / `shortName` / `icon`). `update_category` changes only the fields passed; `nitcGroupId`, `nitcParticipantType`, `groupName`, `shortName` and `icon` can be cleared with `null`. Super user only.                                                                                                                                                             |
| `list_nitc_groups` / `get_nitc_group`                           | The NITC groups (SES non-incident type and tags) with the `categories` that export as each. Super user only.                                                                                                                                                                                                                                                                                                                                                                                 |
| `create_nitc_group` / `update_nitc_group` / `delete_nitc_group` | Manage NITC groups. `update_nitc_group` changes only the fields passed (`nitcTagIds` replaces the whole list). Deleting does not check categories still using the group. Super user only.                                                                                                                                                                                                                                                                                                    |
| `list_ses_nonincident_tags` / `list_ses_reference_data`         | The valid values for those forms: SES tag ids, `nonincidentTypes` (a group's `nitcType`) and `participantTypes` (a category's `nitcParticipantType`; fetched from SES, so can fail when SES is unreachable). Super user only.                                                                                                                                                                                                                                                                |
| `create_location` / `update_location`                           | Add or change a location: `name`, `enabled`, `nitcEnabled` (when NITC export starts; `null` turns it off) and `nitcCompleteOnExport`. `update_location` changes only the fields passed. No SES headquarters field: the site's pages don't set it (location sync does). Super user only.                                                                                                                                                                                                      |
| `list_api_tokens` / `get_api_token`                             | API tokens (`slgn_`): name, `locationGrants`, `readOnly`, creator, `expiresAt`, `revokedAt`, `lastUsedAt`. Never a secret or hash. Super user only.                                                                                                                                                                                                                                                                                                                                          |
| `update_api_token` / `revoke_api_token`                         | Change a token's name, locations, `readOnly` or `expiresAt` (only passed fields change; `expiresAt: null` = never expires), or revoke it for good. Super user only.                                                                                                                                                                                                                                                                                                                          |
| `get_audit_log`                                                 | The record of changes, newest first: `entries` (time, action, `entityType`, `entityLabel`, location, actor, field-level `changes`) and `pageInfo`. With `locationId` it is that location's log, open to Admin, Read only and super users; without it, every location plus global records (users, categories, tokens), super user only. `entityTypes` filters by kind; `first` (max 200) and `after` page. `ip` and `actor.via` are shown to super users only.                                |
| `update_my_settings`                                            | Change your own `dailyEmailLocationIds` (the complete list of locations whose daily summary you get; locations you can access only) and/or `disaggregateVirtualPeriods`. Passing neither is an error.                                                                                                                                                                                                                                                                                        |
| `list_connected_apps` / `revoke_connected_app`                  | The AI clients and other apps you have authorised (the Connected apps page): client name, redirect host, created/last used, `refreshExpiresAt`, with `thisConnection` on the grant the call itself came in on. Revoking that one ends the session (`endedThisConnection`). `userId` (list) is super user only for anyone but yourself; a super user can revoke anyone's grant, anyone else only their own.                                                                                   |
| `list_passkeys` / `rename_passkey` / `delete_passkey`           | Your passkeys: id, name, created/last used, never key material. Rename and delete work on your own passkeys only, even for a super user; `list_passkeys`'s `userId` is super user only for anyone but yourself. Adding a passkey is done in the browser.                                                                                                                                                                                                                                     |
| `submit_feedback`                                               | Send the seslogin team a help request as a Toolbox ticket from your own address (subject, message). Sends real email. If Toolbox isn't configured on the server the tool says so and points at support@seslogin.com, like the site's help dialog.                                                                                                                                                                                                                                            |

**Not exposed, on purpose:**

- _Creating API tokens_ (`createApiToken`). An MCP grant is revocable and expires, while an
  `slgn_` token is a long-lived credential that works on `/graphql` outside this tool set,
  so a grant must not be able to mint one. The API token tools never return a secret or
  hash.
- _Enrolling or reactivating kiosks, and the pending-enrolment lookup_ (`bindKioskDevice`,
  `pendingEnrollmentKey`). A device is only bound to a location by a
  person scanning its QR code in the browser.
- _Login, logout and auth codes._ They mint or end the credentials this endpoint is
  already authenticated with.
- _Passkey registration and login._ The WebAuthn ceremonies need the user's authenticator
  in the browser. Passkeys can be listed, renamed and deleted.
- _OAuth consent_ (`approveOauthAuthorization`, `oauthAuthorizationRequest`). Approving an
  app is the user's own decision on the site, not an AI client's. Connected apps can be
  listed and revoked.
- _Kiosk-only (`Session`-guarded) and edit-link-only (`PeriodLink`) fields._ They
  authenticate a device or a member's single link, neither of which can be this user.

**Times.** Any time argument takes Unix seconds (an integer) or a string: RFC 3339
with an offset (`2026-10-16T09:00:00+11:00`), a local `YYYY-MM-DDTHH:MM[:SS]` /
`YYYY-MM-DD HH:MM[:SS]`, or a date `YYYY-MM-DD` (midnight). Strings without an
offset are Australia/Sydney local time (a time that happens twice at the DST
fall-back takes the earlier one; one that doesn't exist is an error). Results
keep each Unix-seconds timestamp and add a `<name>Sydney` RFC 3339 sibling
(`createdAt` and `createdAtSydney`). Durations stay in seconds. Report day buckets come
in two kinds: `dailyPeriods7D[].dayStart` in `get_dashboard` is a Unix time at the start
of a _UTC_ day, while the `date` in `summarize_activity` is a Sydney calendar date
string.

**Partial updates.** `update_*` tools fetch the record, overlay only the arguments
you pass and send the whole thing: an omitted argument keeps its value, and on
a nullable field an explicit `null` clears it (stated per tool).

**Structure.** `src/mcp/mod.rs` is the transport; `src/mcp/args.rs` the argument,
time and merge helpers; `src/mcp/tools/<domain>.rs` the tools, each with a
`catalogue()` and a `call()` that `tools/mod.rs` chains.

Every tool runs a **fixed** GraphQL document against the in-process schema
with your verified identity attached exactly as the GraphQL endpoint itself
builds a request, so a non-super token gets the same authorization errors
from `list_users`/`create_user`/etc. that the admin UI would; only `whoami`,
`get_user` (on your own id), the category reads, the own-account tools (settings, connected apps, passkeys, feedback), `get_audit_log` for your own locations and the location/member/period/report/kiosk
tools (for your own locations) work; the category/NITC/location/API-token administration
tools are `SuperUser` in GraphQL and refuse everyone else. Where a GraphQL read doesn't itself check the caller's grants
(`location`, `Location.people` and the six `Location.periodSummaryBy*` resolvers behind `summarize_activity`), the tool does, and the period and kiosk
tools check again even where the resolver does (`period`, `Location.periods`, `Query.session`, `Location.sessions`, `Location.auditLog`), so a tool only ever narrows access. A single member (`get_member`, `find_member_by_number`, `list_member_periods`) is read through `Query.person`, which allows an Admin or Read only grant at any of the member's units (primary or secondary); `update_member` and `delete_member` still need Admin at the primary unit. A tool failure (a guard rejection, a
validation error) comes back as an ordinary JSON-RPC _success_ whose
`CallToolResult` carries `isError: true` and the message — not a transport
error — so a client can show it inline rather than treating the whole request
as failed.

**Revoking access:** under Settings → Connected apps (see above), or by
disabling the user, which blocks every credential kind immediately.

**Local testing:** `make dev-local` runs `poem-local` with a permissive CORS
policy, so the browser-based
[MCP Inspector](https://github.com/modelcontextprotocol/inspector)
(`npx @modelcontextprotocol/inspector`) works against
`http://localhost:8000/mcp` end-to-end, including the OAuth flow. The same
Inspector run against a _deployed_ server will fail the discovery/registration
requests to CORS — production intentionally doesn't allow arbitrary
browser-origin JS to hit its OAuth endpoints; use `claude mcp add` or a
claude.ai connector there instead.

## Members at several units

A member's primary unit is `Person.location_id`, the unit member sync lists them at in
the SES API; the other units they volunteer at are
`secondary_location_ids` (directory sync). `Location.people` (and so the MCP
`list_members`), `dashboardSummary`, `badgeLeaderboard` and the weekly badge digest use
`list_members_for_location`, which lists both. `Person.locationId` is always the primary
unit, `Person.isMemberOf(locationId)` says whether a unit is one of theirs, and
`Person.viewerCanEdit` is write access at the primary unit, matching `updatePerson` and
`deletePerson`. `cli person list --include-secondary` lists a unit the same way; its
default is the primary-only list.

A member is a _visitor_ only at a unit that is none of theirs: `!person.is_member_of(location)`,
never `location_id != location.id`. So `scanRegister2(confirmVisitor: true)` signs a member of
the kiosk's unit (primary or secondary) in without `CONFIRM_VISITOR`, and a secondary unit counts
like the primary unit for badges: it earns no "visiting" credit there (away check-ins, distance badges).
Badges are worked out when gamification is on at the kiosk's unit and at _any_ of the member's
units (kiosk scans, directly-created periods and `badge-nightly` alike); distance badges
measure from the nearest of the member's units that has coordinates. The admin Activity pages
label a visitor "Visiting from <unit>" and a member whose primary unit is elsewhere "Primary: <unit>".

## Perpetual trophies

Thirteen badges that belong to a **unit**, not a member, each with exactly one holder at a
time (`src/trophies.rs`). Whoever beats the holder takes it, and every change of hands is
kept as a reign in the `trophy` table (see SCHEMA.md). Two kinds:

- **Standing records** (The Boomerang: longest gap between sign-ins at the unit; The
  Odometer: a member's furthest sign-in at a unit that is none of theirs, from the
  nearest of their own units). A claim counts for 365 days; a strictly bigger one takes
  the trophy. When the holder's claim ages out, the best claim still inside the window
  takes over, or the holder keeps it if there is none.
- **Rolling leads** (the other eleven), scored nightly over a trailing window (The
  Chain counts a current weekly run, and The Sash every badge the member has earned at
  the unit, with no window). A challenger
  must strictly beat the holder's current score and meet the minimum; a quiet holder
  keeps it until passed, or until their own score falls below the trophy's
  `keep_minimum` (`lapsed`; the same as its minimum except The Kettle and The Padlock,
  which take 3 busy days in 60 to win but are kept while at least 1),
  when it passes to whoever leads or goes vacant if nobody qualifies.

A reign records the best score the holder reached while holding it (the holder row's
`best_value`) and the score the next holder took it with (`ended_by_value`), so the
history reads sensibly even when a rolling holder's score had fallen by the time they lost
it.

Ties go to the holder, and between challengers on the same score, whoever reached it
first. The Sash, most badges at the unit, breaks a tie on the count like a medal table
before that: more gold badges, then silver, then bronze (`Standing::tiebreak`; starter,
wildcard and passport stamp badges count towards the total only). A challenger level on
the count takes it from the holder only with a better medal count; level on both, the
holder keeps it. It counts what the Badge Report's leaderboard counts
(`badges::awards_in_range` at the unit), so it is decided after the night's personal
badges. The badge leaderboard (`Location.badgeLeaderboard`, on the dashboard and the
kiosk) and the Badge Report's members table rank by the same rule, through
`trophies::medal_count`: badges, then medals, then whoever reached their count first
(their latest badge); `rank` is shared only by members level on badges and medals.

Only a unit's own members (primary or secondary) can hold its trophies. Every
hours-based trophy counts a sign-in at most 12 hours, so nothing rewards a long shift.

`trophy_nightly::run`, at the end of `badge-nightly` (`seslogin-badge-nightly`), is the
source of truth: for every unit with gamification on it reads 372 days of sign-ins,
scores each trophy, and writes what changed with `write_trophy`, which is conditional on
the holder row's version. It also catches what a kiosk scan can't: a record whose period
was deleted or edited reverts to the best claim still standing (or goes vacant), a claim
that has aged out passes on, and a holder who is no longer a member hands the trophy to
the leader (or leaves it vacant). Each change writes a reign for the old holder and
notices for the member who took it and, if they were beaten, the one who lost it. A
dry run (`badge-nightly` without `--apply`) logs the changes instead. A unit that fails
is logged and skipped. `cli trophy list --location <id>` shows a unit's cabinet.

On a kiosk scan (`trophy_scan.rs`, under the same switches as badges: `kiosk_badge_member`)
a sign-in can take a standing record on the spot: The Boomerang when it is at one of the
member's units (the gap since their previous sign-in there), or The Odometer at each of
their units with gamification on when it is at a unit that is none of theirs
(`away_distance_km`). A take writes the reign and a `lost` notice for the old holder, and
a version conflict is left for the nightly run. `scanRegister2` (on a sign-in) and
`scanSignOutWithBadges` return `trophyChanges`: what this scan took, plus the member's
unseen notices at each of their units, which are then deleted. A kiosk that doesn't
select `trophyChanges` still makes claims but leaves the notices for one that does.

### Badge congratulations emails

`badge_congrats::run` (`seslogin-badge-congrats`, 19:00 Sydney daily; `badge-congrats`
by hand, a dry run unless `--apply`, with `--person-id` and `--override-to` for testing)
emails each member what they won: every badge awarded to them in the last 3 days,
wherever they earned it, and every trophy they took at a unit of theirs in that time and
still hold, with who they took it from. A member is mailed when any of their units
(primary or secondary) has gamification and `badge_emails_enabled` on, which is off by
default, at the email directory sync stored for them; no email, no message. A member who
turned them off on their member settings page (`Person.badge_emails_off_at`) is skipped,
and each email ends with a link to that page (an `slms_` token good for 2 weeks, minted
only when the email is sent, so a dry run shows a placeholder). The 3-day
look-back covers `badge-nightly` dating a badge back to the sign-in that earned it and a
missed run, and an `ephemeral_state` record per member (`badge-congrats:<person id>`,
kept 7 days) lists what has been mailed, so each win is mailed once. The record is written
after the send: if it fails the member may be mailed a win twice, but never misses one.
Badge icons are the PNGs in `web/public/image/badges/png/`, since Gmail and Outlook
don't show SVG.

## Tally (members)

Tally is for **members**, not users: every Tally field below admits only an
`AuthInfo::Member`, which only Tally sign-in issues (see "Tally sign-in"). A
member can use every unit they belong to (their primary unit and their secondary
units, `AuthInfo::Member::member_location_ids`), plus every unit the user signed in alongside
them holds either role at (every unit for a super user); `require_member_location`
in `graphql/auth.rs` is the one check. Users on their own (even super users), kiosks,
API tokens and edit links are refused.

Tally's own features (tasks, notes, equipment and the rest) run on Tally's own
backend now. What is left here is what Tally needs to sign members in and out
(see "Self sign-in (Tally)"), reached from two queries (`graphql/tally.rs`):

- `tallyViewer` — the member (`member`, `name`, `homeLocationId`, and
  `memberLocationIds`: every unit they belong to, primary first, which tells "my units"
  apart from units reached only through the user's grants), the email of
  the user signed in alongside if any (`userEmail`), whether that user is a super
  user (`isSuper`) or a developer (`isDev`, which shows Tally's environment
  picker), and every unit they can use (`locations`, by name: the ones they belong to plus
  the user's).
- `tallyLocation(id)` — one unit the member can use: its `id`, `name` and `zone` (the
  unit's SES zone, another `TallyLocation` whose `id` and `name` anyone who sees the unit
  may read). The core `Location` type stays closed to members.

Audited writes by a member record `actor_kind: member`.

## Self sign-in (Tally)

A member signs themselves in and out from the Tally app, exactly as they would by typing
their member number at a kiosk at their primary unit, or at another unit they can use in Tally (a secondary unit included)
(`src/graphql/self_sign_in.rs`).

- **Who:** only a member signed in to Tally. Users on their own, kiosk sessions, API tokens
  and edit links get `FORBIDDEN`. No location grant is needed: being the member is the whole
  authority, read fresh on every call, and the member must still exist and not be deleted.
  The MCP interface deliberately has no tool for this.
- **Which unit:** `selfSignInStatus` and `selfSignIn` take an optional `locationId`. Without
  it they act at the primary unit. Any unit given must be one the member can use in Tally — one
  they belong to (primary or secondary, no user grant needed), a unit the user signed in alongside them holds either
  role at, or any unit for a super user (`require_member_location`) — else
  `FORBIDDEN`; one that doesn't exist is `NOT_FOUND`. This is the app's version of a member
  signing in at another unit's kiosk.
- **One unit at a time:** only periods at the chosen unit count, as the kiosk scopes by
  location. A period open at another unit (say, via that unit's kiosk) is ignored, and
  `selfSignIn` may open a period alongside it.
- `Query.selfSignInStatus(locationId)` returns `{ person, location, openPeriod, quickPick }`,
  or null when the caller has no linked member. `quickPick` is the kiosk's sign-out shortcuts
  (`build_quick_pick`), computed only when selected, and null if building them fails.
- `SelfSignInStatus.location` is the unit the status is for. `whosHere` is the kiosk's
  "Who's here" list for that unit: `[{ id, name, guest, startTime, isMe }]` for every open,
  non-deleted period there (members and guests), oldest first (ties by id), capped at 500. `name` is "First Last", the guest's
  name ("Guest" if blank) or "Unknown member" for a missing or deleted member; `isMe` marks
  the caller's own period. It is deliberately narrow (no guest reason, member number or
  other period fields), needs no location grant at any unit the member belongs to, and is computed only when selected.
- `selfSignIn(locationId)` returns the newest open period at that unit unchanged if there is
  one (a double tap never opens two), otherwise opens one with no kiosk session and publishes
  the realtime event. Without a linked member it fails `BAD_REQUEST`.
- `selfSignOut(id, expectedVersion, startTime, endTime, categoryId)` closes one of the
  member's own periods at whichever unit. It takes Unix seconds and refuses (messages are written for the member to read): `NOT_FOUND` if the period is
  missing or deleted; `BAD_REQUEST` for a guest period; `FORBIDDEN` if it is not the linked
  member's; `CONFLICT` if it is already signed out or `version != expectedVersion`;
  `BAD_REQUEST` unless `startTime < endTime`, the end is at most 60 seconds ahead of the
  server clock, and the category exists and is enabled. It leaves the comment alone, records
  no sign-out session, then enqueues the NITC export and publishes the realtime close, as
  `scanSignOut` does.
- **Race safety:** the write is `db::PeriodUpdateShape::TimeCategory` with
  `expected_version: Some(..)`, conditional on `v = :expected AND attribute_not_exists(end_time)`.
  A kiosk or admin that gets in between makes it fail with `db::Error::Conflict`, surfaced as
  `CONFLICT`, so an app sign-out never silently overwrites another. Every other caller passes
  `None`, which only requires the row to exist.
- Writes are audited with the member as the actor, like any other period write. Periods made
  this way have no `signedInSession` / `signedOutSession`, which the admin pages already
  render as plain times (and blank cells in report exports), like admin-created periods.

```graphql
query {
  selfSignInStatus {
    person {
      firstName
    }
    openPeriod {
      id
      version
      startTime
    }
    whosHere {
      id
      name
      guest
      startTime
      isMe
    }
  }
}
mutation {
  selfSignIn {
    id
    version
  }
}
# At another unit the member can use:
mutation {
  selfSignIn(locationId: "TestBUnit001") {
    id
    version
  }
}
```

## Request telemetry

Every API request writes one flat JSON `api_request` line to stdout (`telemetry::RequestEvent`), whatever it was and however it ended: GraphQL, `/mcp`, the OAuth routes, a refused credential, a malformed body. It carries the method, path, status, sizes, latency, GraphQL operation, caller type and ID, how authentication went, error counts and codes, and DynamoDB usage (`ddb_read_calls`, `ddb_write_calls`, `rru`, `wru`). `auth_ms` and `execute_ms` are the parts of `latency_ms` spent authenticating and running GraphQL. `location_id` is the location the access checks in `graphql::auth` allowed the caller to use, or else the kiosk's or member's own unit; a request that used several has only `location_count`. `resolver_count` counts every GraphQL field resolved, plain struct fields included, and `slowest_resolver` is the one that took the longest itself, not counting its sub-fields (a wait for the DataLoader does count). `telemetry::observe` wraps the whole request, in the Lambda and in `poem`; code that learns something about the request adds it with a `telemetry::note_*` function rather than logging an event of its own.

Nothing in it may be unfit to send to a third party: IDs only, never a name, email, IP address, credential, query string, GraphQL variable or error message. Reasons for failures go in ordinary log lines, found by `request_id` (the Lambda request ID).

The events are sent on to Honeycomb (US region, dataset `seslogin-api`) within seconds: a subscription filter on each API's CloudWatch log group invokes `seslogin-honeycomb` (`api/src/honeycomb.rs`), which posts them to Honeycomb's batch API with their own timestamps and sample rates. The API itself sends nothing. `infra/honeycomb.tf` lists which environments are included, and `service` (the Lambda's function name) tells them apart. When Honeycomb can't be reached, Lambda retries twice and then drops the batch, leaving the lines only in CloudWatch; what went wrong is in `/aws/lambda/seslogin-honeycomb`.

Every request is logged to CloudWatch, but only the lines with `sampled` true go to Honeycomb: one in four ordinary GraphQL queries, and every request that had an auth error, any 4xx/5xx or GraphQL error, took over a second, used DynamoDB heavily (20 calls or 50 units), or wasn't a query at all (mutations, MCP, OAuth). `sample_reason` says which applied. `SampleRate` (1 or 4) is how many requests the event stands for; the forwarder passes it on as Honeycomb's sample rate, which weights counts, sums and percentiles. The rules are `telemetry::SampleReason`.

In Logs Insights: `filter log_type = "api_request" | stats count(*), pct(latency_ms, 95) by operation_name`.

## Metrics (Prometheus)

`seslogin-metrics` (`src/metrics.rs`) serves `/metrics` for Prometheus to scrape over a Function URL. It is a pull because the Prometheus server is on a private network that accepts no inbound connections. It covers the production tables, so prod, preprod and qa together, and never test.

Every request needs the scrape token as a bearer token. The Lambda has only its SHA-256 (`METRICS_TOKEN_SHA256`, Terraform's `metrics_token_sha256`), and with none set it refuses everyone. Its IAM role can only read the few tables and queues it reports on.

| Metric                                                | Labels                                                       | What it is                                                                                                                                                                                                                                                                                                 |
| ----------------------------------------------------- | ------------------------------------------------------------ | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `seslogin_signed_in`                                  | `location_id`, `kind`, `age`                                 | People signed in now. `kind` is `member` or `guest`; `age` is `under_12h` or `over_12h`, the latter having probably forgotten to sign out                                                                                                                                                                  |
| `seslogin_sign_ins_total`                             | `location_id`, `method`, `kind`                              | Sign-ins. `method` is `kiosk` or `tally`                                                                                                                                                                                                                                                                   |
| `seslogin_sign_outs_total`                            | `location_id`, `method`, `kind`                              | Open sign-ins closed. `method` is `kiosk`, `tally`, `admin`, `edit_link` or `auto` (closed after 30 days; see `period_auto_close.rs`)                                                                                                                                                                      |
| `seslogin_active_members`                             | `window`                                                     | Different members who signed themselves in or out in the last `5m`, `1h`, `8h`, `24h`, `7d` or `30d`. Not guests, nor what an admin did for a member                                                                                                                                                       |
| `seslogin_logins_total`                               | `site`, `method`, `result`                                   | Attempts to log in to the `admin` site, `tally` or `member_settings` with a `code` or `passkey`. `result` is `success` or why not: `no_code`, `code_expired`, `too_many_attempts`, `wrong_code`, `passkey_refused`, `no_account` or `error`. Kiosks don't log in; theirs are requests with `auth_rejected` |
| `seslogin_emails_total`                               | `type`, `result`                                             | Emails handed to Amazon SES, by type (`mail::EmailKind`); `result` is `accepted` or `failed`                                                                                                                                                                                                               |
| `seslogin_email_events_total`                         | `type`, `event`                                              | What became of them: `delivered` (to the receiving server, though maybe to junk), `bounced`, `soft_bounced`, `complained`, `rejected`, `delayed` or `rendering_failed`                                                                                                                                     |
| `seslogin_nitc_exports_total`                         | `stage`, `outcome`                                           | Queued NITC exports worked on. `stage` is `period` (assigning one to its NITC event) or `event` (sending that to SES, where `synced` is one that reached it). `failed` ones are retried and counted each time                                                                                              |
| `seslogin_job_runs_total`                             | `worker`, `result`                                           | Runs of each worker job's Lambda; a queue consumer's is one message. A run that times out isn't counted, so watch the last success too                                                                                                                                                                     |
| `seslogin_job_run_seconds_total`                      | `worker`                                                     | Time spent running                                                                                                                                                                                                                                                                                         |
| `seslogin_job_last_success_timestamp_seconds`         | `worker`                                                     | When the job last succeeded                                                                                                                                                                                                                                                                                |
| `seslogin_kiosk_last_contact_timestamp_seconds`       | `session_id`, `name`, `location_id`, `env`                   | When each working kiosk last checked in                                                                                                                                                                                                                                                                    |
| `seslogin_member_sync_last_success_timestamp_seconds` | `location_id`                                                | When the unit's members last synced from SES                                                                                                                                                                                                                                                               |
| `seslogin_synced_members`                             | `location_id`                                                | Members linked to SES, by primary unit, as counted by the unit's last member sync (daily). Not deleted members, nor any added by hand that SES doesn't list                                                                                                                                                |
| `seslogin_queue_messages`                             | `queue`, `state`                                             | Messages in the SQS queues and their dead-letter queues                                                                                                                                                                                                                                                    |
| `seslogin_location_info`                              | `location_id`, `name`                                        | Always 1: joins a unit's name onto the others                                                                                                                                                                                                                                                              |
| `seslogin_api_requests_total`                         | `service`, `operation_type`, `operation`, `status`, `result` | API requests. `result` is `ok`, `graphql_error` (an expected error, such as `NOT_FOUND`), `client_error`, `auth_rejected`, `clock_skew` or `server_error` (a 5xx or an `INTERNAL` error)                                                                                                                   |
| `seslogin_api_request_duration_seconds`               | `service`, `operation_type`, `operation`                     | Histogram of request latency                                                                                                                                                                                                                                                                               |
| `seslogin_api_cold_starts_total`                      | `service`                                                    | Requests that were the first on a new Lambda instance                                                                                                                                                                                                                                                      |
| `seslogin_api_dynamodb_units_total`                   | `service`, `kind`                                            | DynamoDB request units used by requests; `kind` is `read` or `write`                                                                                                                                                                                                                                       |
| `seslogin_ingested_events_total`                      | `source`                                                     | Log events counted, by the Lambda that logged them                                                                                                                                                                                                                                                         |
| `seslogin_ingested_last_event_timestamp_seconds`      | `source`                                                     | When the newest of them happened                                                                                                                                                                                                                                                                           |
| `seslogin_collector_success`                          | `collector`                                                  | 0 for a part of the scrape that couldn't be read, whose metrics are then missing                                                                                                                                                                                                                           |
| `seslogin_metrics_build_info`                         | `revision`                                                   | Always 1                                                                                                                                                                                                                                                                                                   |

No label may identify a person: unit and kiosk names are fine, a member's, user's or guest's name, email or ID is not.

The gauges are read at scrape time (`metrics/live.rs`). The totals of what has happened are counted from log lines: a CloudWatch subscription filter on each log group invokes `seslogin-metrics-ingest` (`metrics/ingest.rs`), which adds them to the `metric` table, usually within seconds. No request waits on it. The lines are the API's `api_request` ones and, for what they don't say, `metric` ones (`metrics/events.rs`), logged only on Lambda. What became of each email comes from SES's events (`metrics/ses_events.rs`), matched to its type by a tag `sesmail` puts on the message; ones sent from test, or by hand, are skipped. A batch is counted once even if delivered twice; one that still fails after Lambda's two retries is lost, and why is in `/aws/lambda/seslogin-metrics-ingest`. The filters exist only while `metrics_token_sha256` is set.

`service` is the API Lambda's name. `operation` is the name the client gave, so it is kept only for a request whose sign-in was accepted, or for one of the operations our pages send before sign-in (`PUBLIC_OPERATIONS` in `metrics/ingest.rs`: add a new one there); anything else is `other`.

`seslogin_active_members` comes from when each member was last active, also in the `metric` table. Fill that in once from the last 30 days of periods, or the longer windows start from nothing:

```bash
cargo run --bin cli -- --dry-run metrics backfill-activity   # then without --dry-run
```

To see what would be served from the database `DB_PREFIX` names (it only reads):

```bash
cargo run --bin metrics
```

### Prometheus configuration

```yaml
scrape_configs:
  - job_name: seslogin
    scheme: https
    scrape_interval: 60s
    scrape_timeout: 30s
    authorization:
      credentials_file: /etc/prometheus/seslogin_token
    static_configs:
      - targets: ["<host of terraform output metrics_function_url>"]
```

To make or change the token, put a new one in that file with no trailing newline, set its hash in `terraform.tfvars` and apply:

```bash
openssl rand -hex 32 | tr -d '\n' > seslogin_token
shasum -a 256 < seslogin_token   # metrics_token_sha256
```

### Useful queries

With a 60-second scrape, use ranges of at least 3 minutes. `increase()` can't see the first event of a series that didn't exist before it, so a rare operation's first request doesn't show.

```promql
# People signed in, by unit name
sum by (name) (seslogin_signed_in * on (location_id) group_left (name) seslogin_location_info)
# Kiosk sign-ins in the last hour, by unit
sum by (location_id) (increase(seslogin_sign_ins_total{method="kiosk"}[1h]))
# Failed logins in the last hour, by why
sum by (site, result) (increase(seslogin_logins_total{result!="success"}[1h])) > 0
# Emails sent today, by type
sum by (type) (increase(seslogin_emails_total{result="accepted"}[24h]))
# Kiosks that haven't checked in for 30 minutes
time() - seslogin_kiosk_last_contact_timestamp_seconds > 1800
# Prod kiosks that checked in in the last 24 hours
count(time() - seslogin_kiosk_last_contact_timestamp_seconds{env="prod"} < 86400)
# Members synced from SES
sum(seslogin_synced_members)
# Requests a minute, by result
sum by (result) (rate(seslogin_api_requests_total[5m])) * 60
# Share of requests that failed on our side
sum(rate(seslogin_api_requests_total{result="server_error"}[5m])) / sum(rate(seslogin_api_requests_total[5m]))
# 95th percentile latency by operation
histogram_quantile(0.95, sum by (le, operation) (rate(seslogin_api_request_duration_seconds_bucket[5m])))
# Work that failed for good
seslogin_queue_messages{queue=~".*-dlq", state="visible"} > 0
```

### Suggested alerts

```yaml
groups:
  - name: seslogin
    rules:
      - alert: SesloginMetricsDown
        expr: up{job="seslogin"} == 0 or seslogin_collector_success == 0
        for: 10m
      - alert: SesloginIngestStalled
        # A kiosk polls all day, so prod's API is never quiet this long.
        expr: time() - seslogin_ingested_last_event_timestamp_seconds{source="seslogin-api"} > 1800
      - alert: SesloginServerErrors
        expr: sum by (service) (increase(seslogin_api_requests_total{result="server_error"}[10m])) > 5
      - alert: SesloginDeadLetters
        expr: seslogin_queue_messages{queue=~".*-dlq", state="visible"} > 0
      - alert: SesloginJobFailed
        expr: sum by (worker) (increase(seslogin_job_runs_total{result="failed"}[1h])) > 0
      - alert: SesloginLoginCodesFailing
        expr: increase(seslogin_emails_total{type=~"login_code|tally_code", result="failed"}[15m]) > 0
```

## Audit log

Every business write (people, periods, kiosk sessions, users, locations, categories, API tokens, passkeys, OAuth grants, …) is recorded in the `{DB_PREFIX}_audit_log` DynamoDB table: who did it, which location(s) it touched, and which fields changed from what to what. The table is defined in `infra/dynamodb*.tf` and documented in `SCHEMA.md`; it must exist (`terraform apply`) for entries to land. It is read through GraphQL (below); there is no UI for it yet.

It is implemented by `audit::AuditingHandler`, a `db::Handler` wrapper that the servers, sync jobs and CLI wrap their DynamoDB handler in (`poem`, `poem-local`, the API Lambda, `member_sync::run`, `location_sync::run`, `cli`, `load-nitc-tags`, `load-category-display`). The actor comes from the `AUDIT_CONTEXT` task-local each entry point sets: `user` (with `actor_via` `oauth_grant:<id>` / `user_token:<id>` / `oauth_client:<id>` when not a plain web login), `member` (a member signed in to Tally, by person ID, `actor_via` `oauth_grant:<id>` or `oauth_client:<id>`), `session` (kiosk), `api_token`, `period_link`, `system` (`actor_id` is the job: `member-sync`, `location-sync`, `cli`, `load-nitc-tags`, `load-category-display`, `oauth-refresh-reuse`), `unauthenticated`, or `unknown` when a write was made with no context set (a bug; it logs a warning).

Auditing is **best-effort**: if recording an entry fails it is logged at `error!` (with the entity type and id) and the write still succeeds. Dry runs and read-only servers record nothing, because the write they would describe is refused. Updates that change nothing record nothing.

### Reading the log (GraphQL)

Both views are Relay connections, **newest first**, default page 50 (max 200), and take `first`/`after` (towards older entries), `last`/`before` (back towards newer ones) and an optional `entityTypes` filter (any of the listed kinds; omitted or empty means every kind — the single `entityType` argument it replaces is deprecated but still accepted, and adds to the list). A cursor is the item's `sk` (`{ts:010}#{id}`); a malformed one is a `BAD_REQUEST` error. `first` with `before`, or `last` with `after`, is rejected.

| Field               | Who may read it                                                                                                                                                  | Shows                                                                                                                                                                                                                                                                       |
| ------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `Location.auditLog` | A _user_ with Admin **or** Read only access to the location, or a super user. Kiosk sessions, API tokens and edit links are refused even for their own location. | Entries at that location. A write touching several locations is in each of their logs: a member moved between units, and every change to a person, which is filed at every unit they belong to (primary and secondary). Global records (users, categories, …) are not here. |
| `Query.auditLog`    | Super users only                                                                                                                                                 | Every event once, including global records.                                                                                                                                                                                                                                 |

Each `AuditEntry` has `timestamp` (Unix seconds), `action`, `entityType`, `entityId`, `entityLabel`, `location` (the item's own location; the first one a multi-location write touched in the all-locations view; null for global records), `actor { kind id via label }` and `changes { field before after }`. `before`/`after` are text: a JSON string comes back raw, anything else as compact JSON. `actor.label` is looked up at read time (user email, kiosk name, API token name, job name, "Period edit link"); an unknown `actor_kind` reads as `UNKNOWN`. `ip` and `actor.via` are personal data and are returned to **super users only** (null otherwise).

An `entityTypes` filter is a `FilterExpression` (`entity_type IN (...)`), so a rare type in a busy log can read many rows to fill a page; a malformed row in the table is logged and skipped rather than failing the page.

To inspect entries locally after `make dev-local` / `make local-e2e`, scan the table in DynamoDB Local:

```bash
aws dynamodb scan --table-name seslogin_local_audit_log --endpoint-url http://localhost:8100 --region ap-southeast-2
```

## Category display metadata

A category row can carry the kiosk's presentation of it: `group_name` (the kiosk
group, e.g. "Training"), `short_name` ("AIIMS") and `icon` (the icon name,
"aiims"), exposed as `Category.groupName` / `shortName` / `icon`. It is a
deliberate copy of the hard-coded tree in `web/src/lib/categories.ts`, which the
kiosk still reads; the copy exists for the mobile app. The copy lives in
`api/assets/category-display.json` (one entry per subcategory), and a web test
(`categories.display.test.ts`) fails when it drifts from the kiosk tree.

`updateCategory`'s `groupName`, `shortName` and `icon` are three-state: omitted
keeps the stored value (the admin edit form does not send them), `null` or an empty
string clears it, a string sets it. `createCategory` takes them as optional.

`load-category-display` backfills the file into the database. It is a dry run
unless `--apply`, only touches categories whose three fields differ, skips ids with
no live category, and leaves categories not in the file alone (audited as
`system: load-category-display`). It is not deployed as a Lambda.

```bash
cd api && RUST_LOG=info cargo run --bin load-category-display --          # plan
cd api && RUST_LOG=info cargo run --bin load-category-display -- --apply  # write
```

## Client self-reporting (`X-Client-Info`)

Every request from the web client carries two diagnostic headers, which the server
stores on the caller's session record during the throttled `last_contact` refresh in
`auth::touch_session` — so they cost no writes beyond the one already happening:

- `X-Client-Version` — the build the client is running (unchanged; predates the below).
- `X-Client-Info` — a compact JSON object describing the client, parsed by
  `client_info::ClientReport::from_headers`.

The server folds in two facts of its own: the request's `User-Agent`, and the clock skew
implied by the client's reported `clockMs`. The result is exposed as
`Session.clientInfo` and rendered in the admin kiosk list (environment column) and the
kiosk edit page (full panel).

The most operationally useful field is `env`/`origin`: the `preprod` and `qa` front-ends
talk to the **production** database, so a kiosk running one of those builds is signing
real members in and out — and nothing else in the admin UI would reveal it.
`env` comes from `VITE_ENVIRONMENT`, set per deploy workflow; a build without it reports
`dev`.

Two rules govern the parsing, both enforced by tests in `client_info.rs`:

1. **A bad header never fails a request.** Missing, oversized, malformed, or wrong-typed
   input degrades to "nothing reported". Diagnostics must not be able to lock a kiosk out
   of service.
2. **A parsed snapshot is authoritative.** Fields the client omits are `REMOVE`d from the
   record rather than left in place, so a value on screen is always something the kiosk
   reported at the timestamp in `clientInfo.updatedAt` — never a stale leftover.

Sizes are bounded (2 KB per header, 128 characters per field, 256 for the user agent).

## Member settings page

A standalone page where a member manages their own email settings
(`api/src/member_settings.rs`, `graphql/member_settings.rs`, `web/src/member/`):
whether they get "still signed in" reminder emails
(`Person.signed_in_reminders_off_at`) and badge congratulations emails
(`Person.badge_emails_off_at`). It is neither the admin site nor Tally, and
issues neither an admin session nor an OAuth grant.

Access is an `slms_` token for one member, passed as a GraphQL **argument**
(never an `Authorization` header, which refuses it), so it can't authorise any
other field. It is stored hashed in `ephemeral_state` (see SCHEMA.md). A member
gets one two ways:

- **An email's link.** `sendPeriodEditLink` ends both of its emails,
  `open_period_notice` each sign-out reminder, and `badge_congrats` each
  congratulations email, with
  `<WEB_BASE_URL>/member/settings#token=<slms_…>&email=<email>`, a token good for
  2 weeks. The email rides along in the fragment (which no server sees) so that
  an expired link can send the member to `/member/sign-in` with it filled in.
- **Signing in** at `/member/sign-in`: `requestMemberSettingsCode(email,
turnstileToken)` emails a 6-digit code when exactly one live member has that
  email (always answering `true`), and `signInToMemberSettings(email, code)`
  redeems it for a token good for 1 day. Codes share the `login_code` table, its
  10-minute expiry, 30-second resend limit and 5 attempts.

`memberSettings(token)` reads, `updateMemberSettings(token, signedInReminders,
badgeEmails)` writes whichever settings are given (audited as the member,
`via: member_settings`) and
`signOutOfMemberSettings(token)` deletes the token. An expired, unknown or
signed-out token, or a deleted member's, fails with `UNAUTHENTICATED`.

While a member has reminders off, `sendPeriodEditLink` refuses to remind them
about an **open** entry (`BAD_REQUEST`, naming them), and `open_period_notice`
skips them; a finished entry's "please check" email still goes.

## Sign-out reminders (beta)

`open_period_notice::run` (`seslogin-open-period-notice`, hourly 07:30–20:30 Sydney;
`open-period-notice` by hand, a dry run unless `--apply`) emails people still signed in
the same link and wording as `sendPeriodEditLink`, 12, 24 and 48 hours after they signed
in. It covers entries at locations with `signOutRemindersEnabled` on, which is off by
default and set by a super user (`updateLocation`). To see what turning it on would send:

```bash
cargo run --bin open-period-notice -- --location-id <id>   # or --all-locations
```

Each member gets at most one email in 12 hours, about their oldest due entry, and an entry
first seen more than 36 hours after sign-in is never mailed, so turning a location on
doesn't mail its backlog. The module docs cover the rest: the markers, the caps and what
happens when a send fails.

## Kiosk offline alerts

A unit's Admins can choose people to email when one of its kiosks stops checking in
(`updateSessionOfflineAlert`; who may be chosen and which thresholds a kiosk may have are
in `offline_alert`). `kiosk_offline::run` does the emailing: it scans the session table,
emails each kiosk's recipients once when its `last_contact` passes its threshold, and once
more when it is back, re-checking each recipient's access just before their email. If no
kiosk anywhere has checked in for 30 minutes it emails nobody and reports that instead,
for one SNS alert. It runs as `seslogin-kiosk-offline` every 5 minutes. Nothing on the GraphQL path takes part. To see what a run would send:

```bash
cargo run --bin kiosk-offline --                         # dry run: prints the emails
cargo run --bin kiosk-offline -- --session-id <id> --now <unix seconds>
```

The module docs cover the rest: the one-alert-per-outage record, what a failed send does,
and the global check.

## Kiosk authentication

Kiosks authenticate only with a signed key. A kiosk on its QR screen publishes its public
key (`submitEnrollmentKey`), which records a request in the key's `kiosk_key` row. An admin
scans the QR code and binds the device with `bindKioskDevice`: as a new kiosk, or as an
existing one. That is moving a kiosk to a computer that lost its key, or, when the kiosk
already holds this key, reactivating it. The mutation takes the key's `expectedKeyVersion`
(from `pendingEnrollmentKey.version`) and, for an existing kiosk, its `expectedVersion`, and
refuses either if it changed since the admin's page loaded.

All of them go through `db::SessionStore::bind_session_key`. One DynamoDB transaction uses up
the request in the key's row and binds the row to the target. It releases the key from the
kiosk the row named, still at the version read, and creates or rekeys the target. A lost
race writes nothing. Deleting or retiring a kiosk deletes its key row in the same
transaction (SCHEMA.md's `kiosk_key`). From then on, the kiosk sends
`Authorization: SLKey <fingerprint>.<timestamp>.<signature>` with every request, signing
the request body with its non-extractable P-256 key (`api/src/session_key.rs`,
`auth::verify_signed_key`).

Kiosks never send a bearer token, and any bearer token without a recognised prefix is
refused. No JWTs are issued or accepted: `JWT_SECRET` keeps its old name but only derives
the OAuth client-id signing key (`api/src/server_secret.rs`).

## SES member sync

Set `ses_api_headquarters_id` per location via the admin UI before syncing.

Sync reconciles against `db::list_people_for_location`, the people whose **primary** unit
is the location. Never swap in `list_members_for_location`, which also returns members
of other units who volunteer here (the admin Members page, dashboard and badges use
it): they are absent from this unit's SES payload, so the absence pass would mark and
then soft-delete them.

Sync defaults to dry-run mode (prints planned changes only):

```bash
SES_API_BASE_URL=https://your-ses-api.example.com \
SES_API_KEY=your-static-token \
DB_PREFIX=seslogin_test \
cargo run --bin sync-members --
```

Run sync in apply mode by passing `--apply`:

```bash
SES_API_BASE_URL=https://your-ses-api.example.com \
SES_API_KEY=your-static-token \
DB_PREFIX=seslogin_test \
cargo run --bin sync-members -- --apply
```

Lambda binary (consumes one SQS message per location from the dispatcher; reads config from env vars):

```bash
cargo run --bin sync-members-lambda
```

Optional flags:

- `--location-id L10 --location-id L22` limits syncing to specific locations.
- `--page-limit 100` overrides SES API page size.
- `--max-retries 3` controls retries for transient SES API failures.
- `--max-mutations 500` aborts apply mode if planned writes exceed threshold (default 100).
- `--no-adopt` disables SES ID adoption, which is on by default.
- `--absence-enabled false` disables the departed-member pass, which is on by default.

The defaults for adoption, the absence pass, page size, retries and the mutation cap all
match the `seslogin-sync-members` Lambda's environment in
[`infra/lambda_sync.tf`](../infra/lambda_sync.tf), so a local dry run plans the same
changes the deployed job would. Any of them can still be overridden by the same env var
the Lambda uses (`SES_SYNC_ADOPT`, `SES_SYNC_ABSENCE_ENABLED`, …); an explicit flag wins
over the env var.

Behavior notes:

- Imported SES members are tagged with `members.ses_api_person_id`.
- Updates/deletes only apply to local rows whose `ses_api_person_id` matches SES `person.id`.
- If a row exists with matching `serialnumber` but no `ses_api_person_id`, sync prints a skip message and does not modify that row.
