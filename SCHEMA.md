# Database Schema Reference

seslogin uses DynamoDB as its database backend. All tables are defined in `infra/dynamodb.tf`. Tables come in pairs — a production set with prefix `var.db_prefix` and a test set with prefix `var.db_prefix_test`. All tables use `PAY_PER_REQUEST` billing (on-demand capacity); there is no provisioned throughput to tune.

DynamoDB only enforces uniqueness on the primary key. All other uniqueness requirements (e.g. one registration_number per person) are enforced at the application layer.

In DynamoDB, only attributes that are part of a key or GSI key must be declared in the table definition. All other fields are schema-free per item.

All IDs are exposed to the API layer as opaque UUID strings. Conversion happens inside `dynamodb.rs`, never in callers.

---

## Schema

### `{prefix}user`

| Attribute | Type | Role                 |
| --------- | ---- | -------------------- |
| `id`      | S    | Hash key (PK) — UUID |
| `email`   | S    | GSI hash key         |

**GSIs:**

| GSI           | Hash key | Sort key | Projection | Purpose                                                                 |
| ------------- | -------- | -------- | ---------- | ----------------------------------------------------------------------- |
| `email-index` | `email`  | —        | KEYS_ONLY  | Email-code login: resolve email → user ID without reading the full item |

`username-index` is intentionally absent — username login is not supported in v2.

`KEYS_ONLY` projection is deliberately minimal: the login path only needs the user ID; fetching the full user record happens in a separate `GetItem` call, so paying to replicate all attributes into the index is wasteful.

**Non-obvious attributes (not in table definition):**

- `is_super` (Bool) — superuser flag
- `location_grants` (SS) — string set of location UUIDs where this user is an **Admin** (read and write)
- `location_read_only_grants` (SS) — string set of location UUIDs where this user is **Read only** (can view, cannot change; disjoint from `location_grants`). Omitted when empty, like `location_grants`
- `person_id` (S) — left on some rows by the removed user→member link (`setUserMember`). Nothing reads or writes it any more
- `deleted` (Bool)
- `access_time` (N) — Unix timestamp

---

### `{prefix}category`

| Attribute       | Type | Role                 |
| --------------- | ---- | -------------------- |
| `id`            | S    | Hash key (PK) — UUID |
| `nitc_group_id` | S    | GSI hash key         |

**GSIs:**

| GSI                   | Hash key        | Sort key | Projection | Purpose                                                                                |
| --------------------- | --------------- | -------- | ---------- | -------------------------------------------------------------------------------------- |
| `nitc_group_id-index` | `nitc_group_id` | —        | ALL        | `get_nitc_group`: find all categories sharing a topic group without scanning the table |

**Non-obvious attributes:**

- `parent_name` (S) — the parent category's display name, denormalized into each item during data import. No join is needed to build the full display name; the item already contains `"{parent_name} - {name}"` or equivalent.
- `group_name` (S, optional) — the kiosk group the category sits under (`"Training"`). Display metadata duplicated from the kiosk's hard-coded tree (`web/src/lib/categories.ts`) for the mobile app; backfilled by `load-category-display` from `api/assets/category-display.json`. Omitted, never `Null`, when unset.
- `short_name` (S, optional) — the short name the kiosk shows (`"AIIMS"`). Same provenance as `group_name`.
- `icon` (S, optional) — the kiosk icon's file stem in `web/src/assets/categories/` (`"aiims"`). Only the name is stored; no image is served. Same provenance as `group_name`.
- `nitc_enabled` (Bool)
- `nitc_type` (S) — `'Training'`, `'Other'`, or `'Community Engagement'`
- `nitc_participant_type` (S) — `'Attendee'`, `'Trainer'`, or `'Assessor'`
- `nitc_tag_ids` (SS) — native DynamoDB string set of tag ID strings (e.g. `{"316", "317", "318"}`)
- `enabled` (Bool)

---

### `{prefix}location`

| Attribute | Type | Role                 |
| --------- | ---- | -------------------- |
| `id`      | S    | Hash key (PK) — UUID |

No GSIs. Locations are always fetched by ID or via a full-table Scan (the table has ~279 items; a Scan is acceptable at this scale and avoids the cost of maintaining a GSI).

**Non-obvious attributes:**

- `ses_api_headquarters_id` (S) — the HQ system ID; absent means not linked
- `last_successful_member_sync` (N) — Unix timestamp
- `nitc_enabled` (N) — Unix timestamp NITC export starts from; `0`/absent means off (legacy rows may still hold a Bool, which reads as off)
- `nitc_complete_on_export` (Bool) — only written as `false`, for locations that want their exported NITCs left incomplete in SES; absent (the default) means they are marked completed
- `sign_out_reminders_enabled` (Bool) — only written as `true`, for locations where people left signed in are emailed a link to enter their finish time (`open_period_notice`); absent means off
- `enabled` (Bool)
- `sop_note_on_call`, `sop_note_equipment`, `sop_note_equipment_borrowing`, `sop_note_tasks`, `sop_note_calendar`, `sop_note_map`, `sop_note_reservations`, `sop_note_notes`, `sop_note_photos` (S, each optional) — left on some rows by the removed Tally SOP notes. Nothing reads or writes them any more

Written only by location sync (`api/src/location_sync.rs`), each omitted when SES has no value:

- `code` (S), `latitude` / `longitude` (N) — from the SES API's headquarters record. 29 units have no coordinates
- `zone_location_id` (S) — the location of the unit's zone: the headquarters record's `zone`, resolved through that zone's `ses_api_headquarters_id`. Units only (zones and State Headquarters have none); absent until the zone has a location
- `ses_directory_entity_id` (S) — the SES intranet directory `Entity` this location resolved to, by `code` and then by name (codes are shared across entity kinds, e.g. `CFS`, `COR`, `SEZ`). Absent for State Headquarters, two units missing from the directory, and a few pseudo-units
- `address` / `postal_address` (M) — the entity's "Main address" / "Postal Address": `line1`, `line2`, `suburb`, `state`, `postcode`, `formatted`, each present only when set
- `email` (S) — the entity's "Internet Mail"; `phone` (S) — its "Phone", else its "Mobile"
- `accreditations` (S) — JSON text of the unit's `GET /headquarters/{id}/accreditations` rows, `[{"type", "status", "number"?, "note"?}]` sorted by type. Every returned row is kept, "Not Applicable" included, so "not applicable" and "no record" stay distinct. Units only

---

### `{prefix}person_unit`

One row per (member, SES intranet directory entity) the member is assigned to: their units, plus clusters, Community Action Teams, zone capability units and staff sections. Written only by directory sync, which replaces a member's rows to exactly what their directory record lists. Rows exist only for live members of our `person` table; a member's rows are removed once they are soft-deleted.

| Attribute     | Type | Role                                                                                                            |
| ------------- | ---- | --------------------------------------------------------------------------------------------------------------- |
| `person_id`   | S    | Hash key                                                                                                        |
| `entity_id`   | S    | Range key — the directory `EntityId`                                                                            |
| `location_id` | S    | Sparse GSI hash key — present only when the entity is one of our locations (`location.ses_directory_entity_id`) |

| GSI                 | Hash key      | Sort key | Projection | Purpose                                                                                                                                                                                                         |
| ------------------- | ------------- | -------- | ---------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `location_id-index` | `location_id` | —        | ALL        | A location's members, primary or not. Read by `list_members_for_location` to find a unit's secondary members (it keeps rows with a `membership_type`, then trusts `person.secondary_location_ids`, not the row) |

**Other attributes** (each omitted when absent or empty):

- `entity_name`, `entity_code`, `zone` (S) — from the assignment and the entity
- `membership_type` (S) — the Volunteer assignment's detail (Member, Probationary, Life, …); absent on a staff-only row
- `ranks`, `roles`, `positions` (SS)
- `is_primary` (Bool) — only written as `true`, when `location_id` is the member's `person.location_id`
- `updated_at` (N)

Every Rank and Role sits at an entity where the member also has a Volunteer assignment, and nobody has two Volunteer assignments at one entity, so one row per (member, entity) loses nothing.

---

### `{prefix}period`

| Attribute       | Type | Role                                                                                              |
| --------------- | ---- | ------------------------------------------------------------------------------------------------- |
| `id`            | S    | Hash key (PK) — UUID                                                                              |
| `location_id`   | S    | Item data only (not a GSI key)                                                                    |
| `person_id`     | S    | GSI hash key                                                                                      |
| `start_time`    | N    | GSI sort key                                                                                      |
| `nitc_event_id` | S    | GSI hash key                                                                                      |
| `location_open` | S    | Sparse GSI hash key — present only on open (no `end_time`), non-deleted periods; absent otherwise |
| `location_live` | S    | Sparse GSI hash key — present only on non-deleted periods; absent on deleted periods              |

**GSIs:**

| GSI                              | Hash key        | Sort key     | Projection | Purpose                                                                                                  |
| -------------------------------- | --------------- | ------------ | ---------- | -------------------------------------------------------------------------------------------------------- |
| `location_open-start_time-index` | `location_open` | `start_time` | ALL        | List open non-deleted periods for a location (`onlyActive=true`). Sparse — only open periods are indexed |
| `location_live-start_time-index` | `location_live` | `start_time` | ALL        | List all non-deleted periods for a location (`onlyActive=false`). Sparse — deleted periods are excluded  |
| `person_id-start_time-index`     | `person_id`     | `start_time` | ALL        | List periods for a person, ordered by time                                                               |
| `nitc_event_id-index`            | `nitc_event_id` | —            | ALL        | List all periods assigned to a given NITC event                                                          |

The sparse location indexes (`location_open`, `location_live`) equal `location_id` when present and are REMOVED (not nulled) when a period closes or is deleted. DynamoDB only indexes items where the GSI hash key attribute exists, so the index contains exactly the periods of interest — no filter expression required. Both attributes are maintained by every write path (`start_period_for_person_location`, `create_period`, `end_period`, and all `update_period` variants).

The `start_time` sort key across the location/person GSIs means DynamoDB returns results in ascending time order natively. Descending order requires `ScanIndexForward: false`. Time range filtering (`start_time BETWEEN :low AND :high`) uses `KeyConditionExpression` on the sort key — pushing the filter into the key condition is significantly more efficient than a `FilterExpression`, which would apply after reading all pages.

`ALL` projection is used on every period GSI because period rows are frequently read in full (the calling resolver needs all fields). A `KEYS_ONLY` or custom projection would require a second `BatchGetItem` per result, trading read capacity for storage savings — not worthwhile given the access pattern.

**Non-obvious attributes:**

- `version` (N) — optimistic concurrency counter for NITC export
- `nitc_event_id` (S) — absent until Phase 1 assigns the period
- `nitc_participant_id` (N) — absent until Phase 2 exports the period
- `nitc_exported_version` (N) — absent means never exported
- `signed_in_session_id` (S) — kiosk session that signed the period in; absent for admin-created periods
- `signed_out_session_id` (S) — kiosk session that signed the period out; absent until a kiosk sign-out (admin edits leave it untouched)
- `deleted` (Bool)

---

### `{prefix}person`

| Attribute             | Type | Role                 |
| --------------------- | ---- | -------------------- |
| `id`                  | S    | Hash key (PK) — UUID |
| `location_id`         | S    | GSI hash key         |
| `registration_number` | S    | GSI hash key         |
| `ses_api_person_id`   | S    | GSI hash key         |
| `email_key`           | S    | GSI hash key         |

**GSIs:**

| GSI                              | Hash key              | Sort key      | Projection | Purpose                                                                                    |
| -------------------------------- | --------------------- | ------------- | ---------- | ------------------------------------------------------------------------------------------ |
| `location_id-index`              | `location_id`         | —             | ALL        | List all members at a location for admin views and member sync                             |
| `registration_number-index`      | `registration_number` | —             | KEYS_ONLY  | Batch lookup during kiosk scan-in: registration number → person ID                         |
| `ses_api_person_id-index`        | `ses_api_person_id`   | —             | KEYS_ONLY  | Member sync reconciliation: HQ person ID → local person ID                                 |
| `email_key-index`                | `email_key`           | —             | KEYS_ONLY  | Tally sign-in: email → the member(s) it belongs to (sparse)                                |

`KEYS_ONLY` on the scan-in and sync indexes avoids storing a full copy of each person item per index, since these lookups only need the primary key to drive a subsequent `BatchGetItem` or direct update.

`ses_api_person_id-index` is defined in Terraform. DynamoDB supports adding a GSI to an existing table online via `UpdateTable`; it backfills from existing items automatically while the table stays live, so `terraform apply` will add it in-place with no table recreation required — queries against the GSI will fail only during the brief `CREATING` backfill window.

**Non-obvious attributes:**

- `registration_number` (S) — the SES member registration number (zero-padded)
- `ses_api_person_id` (S) — absent until member sync links the record
- `email` (S) — agency address first, else "Volunteers Primary E-Mail". Written only by directory sync, which never clears it
- `mobile` (S), `phones` (S), `preferred_name` (S) — written only by directory sync (`api/src/directory_sync.rs`). `mobile` is the first `+614…` number among Primary Telephone, Personal Mobile Phone, SMS and Work Mobile Phone. `phones` is JSON text, `[{"number", "types": [..]}]`, one entry per distinct number (faxes excluded), the mobile first. A directory record with no phones keeps the stored `mobile`/`phones`. `preferred_name` is set only when the directory has one
- `secondary_location_ids` (SS) — written only by directory sync, alongside the fields above: the other units the member is a volunteer at, i.e. the `location_id`s of their `person_unit` rows that carry a `membership_type`, less `location_id` as it stood when written. Staff-only rows and entities that aren't one of our locations don't count. Omitted when there are none, and removed when the directory stops listing them. Member sync can move `location_id` between directory syncs, so read it with the primary unit added (`Person::member_location_ids` / `is_member_of`). Read for access: a user, API token or kiosk with access to any of the member's units can read the person (`require_person_access`); writes stay with the primary unit. Read for listings: `list_members_for_location` (`Location.people`, the dashboard, badge leaderboard and weekly digest) includes a unit's secondary members, while `list_people_for_location`, which member sync reconciles against SES, stays primary-only
- `capability_tags` (S) — JSON text of the member's SES API `capabilityTags` (qualifications such as Job Ready, flood rescue levels, driver), `[{"id", "name", "description"}]` sorted by id. Written only by member sync; absent when SES lists none
- `deleted` (Bool)
- `missing_since` (N) — unix seconds at which member sync first saw this person absent from
  their location's SES payload. Absent on a healthy record; cleared by any sync that sees
  them again, and removed on soft-delete so a marker only ever exists on a live row. Once
  it ages past the grace window (default 7 days) the person is soft-deleted. Note the
  absence pass reads the roster through `location_id-index`, which is `ALL`-projected — a
  `KEYS_ONLY` projection there would hydrate every row with `missing_since: None` and
  silently prevent all deletions.
- `signed_in_reminders_off_at` (N) — unix seconds at which the member turned off "still
  signed in" reminder emails on their member settings page (`api/src/member_settings.rs`).
  Absent while they get them. Written only by `update_person`'s `SignedInReminders` shape.
  While it is set, `sendPeriodEditLink` refuses an open entry's reminder and
  `open_period_notice` skips the member.
- `badge_emails_off_at` (N) — unix seconds at which the member turned off badge
  congratulations emails on their member settings page. Absent while they get them.
  Written only by `update_person`'s `BadgeEmails` shape; `badge_congrats` skips the member
  while it is set.
- `contact_feed` (S), `contact_key` (S) — left on some rows by the removed offline sync. Nothing reads them, and their index is gone
- `email_key` (S) — `email` trimmed and lowercased (`db::email_key`), present exactly when
  `email` is. Written and removed with `email` by `update_person`'s `Email` shape. Several
  people may share one, and soft-deleted rows keep theirs, so a lookup returns every match
  and the caller filters. Rows whose email was set before the index existed have no key
  until `cli person stamp-email-keys` backfills them. It is only used by Tally sign-in.

---

### `{prefix}session`

Kiosk sessions. Every kiosk enrols by QR code and holds a key: `key_fingerprint` and `key_expires_at`, with the key's public half on its `kiosk_key` row. It authenticates each request by signature (`SLKey`, see `api/src/session_key.rs`). Kiosks once set up with the removed 6-digit setup code ran on a session JWT. They converted themselves to key auth before JWTs were refused, and `cli session purge-legacy` (since removed) soft-deleted the rest.

| Attribute     | Type | Role                                                                  |
| ------------- | ---- | --------------------------------------------------------------------- |
| `id`          | S    | Hash key (PK)                                                         |
| `active`      | N    | GSI hash key — present (`1`) on live sessions, absent on deleted ones |
| `location_id` | S    | GSI sort key                                                          |

**GSIs:**

| GSI                        | Hash key | Sort key      | Projection | Purpose                                      |
| -------------------------- | -------- | ------------- | ---------- | -------------------------------------------- |
| `active-location_id-index` | `active` | `location_id` | ALL        | Admin UI and CLI: list a location's sessions |

The index is sparse: a row is in it only while it has `active`.

`active` is set to `1` on creation and **removed** on soft-delete, so a deleted session disappears from `active-location_id-index` with no filter expression. Membership in that index is _not_ the same as being usable, though. Rows that can no longer authenticate keep `active` (see the lifecycle table below), so every caller that means "a working kiosk" must also check `Session::is_live` and `key_expires_at`.

There is no `key_fingerprint-index`: kiosk sign-in and set-up find a key's session through its `kiosk_key` row, which, unlike a GSI, is unique and can be read strongly consistent. Nor is there a `code-index`, `active-super-index` or `legacy_id-index`. Setup codes and super-sessions are gone, and v1 IDs are no longer looked up. `legacy_id` is still _stored_ on rows migrated from v1, but nothing indexes or reads it. A `code` attribute may linger on old rows, but nothing reads it.

**Non-obvious attributes:**

- `active` (N) — `1` on live rows; absent on deleted ones
- `key_fingerprint` (S) — hex SHA-256 of the kiosk's P-256 public key (its SPKI DER), which is on the key's `kiosk_key` row; dropped when the key is released or the session deleted
- `public_key` (S) — no longer written. Rows from before the key moved to `kiosk_key` carried it here; `cli session remove-public-keys` clears it, and every key write removes it
- `key_expires_at` (N) — Unix seconds after which signed requests stop authenticating. Slid forward to now + 14 days by the throttled `last_contact` refresh, and set to a short window by `bindKioskDevice` reactivating the kiosk
- `key_released_at` (N) — set when the session's key was handed to a new session enrolled from the same device (`ReleaseKey`). Such a row can never come back online
- `retired_at` (N) — set when `SessionUpdateShape::Retire` hid a session that had been unusable for more than 14 days (see `api/src/session_retire.rs`). The row is otherwise like an admin delete — no `active` or key fields — and this is what tells the two apart
- `last_contact` (N) — Unix timestamp of the last authenticated request, refreshed at most once per `LAST_CONTACT_REFRESH_SECS`
- `client_version` (S), `client_info_updated_at` (N) and the `client_*` attributes — the kiosk's self-reported diagnostics
- `config` (S) — JSON-serialised map of UI config key/value pairs
- `healthcheck_url` (S) — absent if not configured
- `offline_alert_enabled` (BOOL), `offline_alert_after_secs` (N), `offline_alert_user_ids` (SS) — who is emailed when the kiosk goes offline, and after how long (`api/src/offline_alert.rs`). Set only by `updateSessionOfflineAlert` (`SessionUpdateShape::OfflineAlert`, audited, no `v` bump); each is absent when off, unset (the kiosk's default threshold) or empty. The user ids are not checked when read: whoever is emailed is re-checked when an email is due
- `offline_alerted_last_contact` (N) — the offline alert job's own record (`api/src/kiosk_offline.rs`): the `last_contact` it sent an offline alert about, so each outage is alerted once. Set conditionally on `last_contact` still holding that value, and removed when the kiosk is back (`SessionUpdateShape::OfflineAlerted`/`OfflineAlertCleared`, not audited). Nothing on the GraphQL path writes it, and changing the settings leaves it alone
- `created_at` (N) — absent on rows migrated from v1
- `updated_at` (N) — touched by every write except the `last_contact` heartbeat. **Cannot be used to date when a session died:** 115 active rows were bulk-rewritten on 2026-09-08
- `v` (N) — version, bumped by writes that change what a kiosk shows or whether it can authenticate; absent (read as 0) on rows that predate it
- `legacy_id` (S) — v1 session ID; unindexed and unused

**Lifecycle and index membership:**

| State        | How it gets there                                               | `active-location_id-index` | Can authenticate                            | Unusable since                            |
| ------------ | --------------------------------------------------------------- | -------------------------- | ------------------------------------------- | ----------------------------------------- |
| Live key     | Enrolled, and the kiosk checked in within 14 days               | yes                        | yes                                         | —                                         |
| Expired key  | No contact for 14 days                                          | yes                        | no, but an admin can reactivate it          | `key_expires_at`                          |
| Released key | Its device re-enrolled as another session (`ReleaseKey`)        | yes                        | no, never again                             | `key_released_at`                         |
| Deleted      | An admin deleted it (`Delete` removes `active` and keys)        | —                          | no                                          | `updated_at`                              |
| Retired      | Unusable for more than 14 days (`Retire`, see `session_retire`) | —                          | no                                          | (`retired_at` records when it was hidden) |

**Known gaps (from a prod scan on 2026-10-15, before the setup-code kiosks were converted or purged):**

- **Nothing retired unusable rows.** Released and expired key sessions, and lapsed setup-code kiosks, kept `active` forever, so they stayed in `active-location_id-index` (and expired keys stayed in `key_fingerprint-index`). `SessionUpdateShape::Retire` (`api/src/session_retire.rs`) now hides them 14 days after they become unusable, run daily by the checker Lambda (and by hand with `cli session retire-stale`). On 2026-10-15, 108 of the 150 rows in `active-location_id-index` could never authenticate again, and 33 had been dead for more than a year. Most of those were lapsed setup-code kiosks, which the legacy purge has since deleted.
- **Disabling a location does not touch its sessions.** 2 rows sat at a disabled location.

---

### `{prefix}kiosk_key`

One row per kiosk device key: the session it is bound to, and whether the device is on its QR screen asking to be set up. It decides which session a key signs in as, and whether a device can be set up: sign-in reads the row, then requires the session it names to hold the key back and be live. Every write that changes a binding writes the row and the session in one transaction.

| Attribute     | Type | Role          |
| ------------- | ---- | ------------- |
| `fingerprint` | S    | Hash key (PK) |

No GSIs. Native TTL on `ttl`.

**Non-obvious attributes:**

- `public_key` (S) — base64 SPKI DER of the device's P-256 key. The only copy: sign-in checks signatures with it
- `session_id` (S) — the session holding this key. Present **if and only if** the key is bound. `kiosk_key(f).session_id = s` exactly when `session(s).key_fingerprint = f` and `s` is active, and both sides are written in one transaction
- `bound_at` (N) — when it was bound
- `requested_at` (N), `request_expires_at` (N) — when the device last published the key from its QR screen (`submitEnrollmentKey`), and 30 minutes after. The device is asking to be set up while `request_expires_at` is in the future. A request never changes `session_id`
- `ttl` (N) — set only on unbound rows (to `request_expires_at`), so a request nobody acted on disappears. Absent on bound rows
- `v` (N) — version, bumped when the binding changes; not by a request

**Writes.** Each one that changes a binding is a single transaction, every item conditioned on the version it was read at, so a lost race writes nothing:

- **Request** (`submitEnrollmentKey`): refreshes `requested_at` and `request_expires_at`; on a missing or unbound row also sets `public_key` and `ttl`. Never changes `session_id`, so re-publishing can't undo a bind.
- **Bind** (`bindKioskDevice`, `db::Handler::bind_session_key`): the device must be asking, and `v` must match the `expectedKeyVersion` the admin's page loaded. Uses up the request and binds the row (`session_id`, `bound_at`, removes `ttl`, bumps `v`), releases the key from the session the row named before, creates or rekeys the target session, and unbinds the target's previous key, if it had one. Reactivating a kiosk is a bind to the session that already holds the key.
- **Unbind** (deleting or retiring a kiosk, `ReleaseKey`, and a bind's previous key): the session write plus the key row, conditioned on it still naming that session. The row is deleted, unless the device is still asking to be set up: then it is kept as an unbound request that expires with its `ttl`, so an admin can scan it straight away.
- The heartbeat writes only the session row, so steady kiosk traffic never writes `kiosk_key`.

---

### `{prefix}nitc_event`

| Attribute     | Type | Role                 |
| ------------- | ---- | -------------------- |
| `id`          | S    | Hash key (PK) — UUID |
| `location_id` | S    | GSI hash key         |
| `topic_date`  | S    | GSI sort key         |

**GSIs:**

| GSI                            | Hash key      | Sort key     | Projection | Purpose                                                              |
| ------------------------------ | ------------- | ------------ | ---------- | -------------------------------------------------------------------- |
| `location_id-topic_date-index` | `location_id` | `topic_date` | ALL        | Find or create the event for a given location, topic group, and date |

`topic_date` is a composite sort key: `"{nitc_group_id}#{event_date}"` — for example `"42#2026-05-01"`. This design allows:

- **Exact match** (`topic_date = "42#2026-05-01"`) — used by `get_nitc_event_for_day`
- **Prefix query** (`begins_with(topic_date, "42#")`) — potential future use to list all events for a topic group at a location

Encoding both dimensions into a single string sort key avoids the need for a composite key attribute or a second GSI. The `#` separator is safe because neither `nitc_group_id` nor dates contain `#`.

`ALL` projection is used because Phase 2 always needs the full event record (version, ses_api_nitc_id, etc.) immediately after the lookup.

**Non-obvious attributes:**

- `nitc_group_id` (S) — the NITC topic group ID; same value as the prefix of `topic_date`
- `ses_api_nitc_id` (N) — absent until Phase 2 creates the event in the SES API
- `version` (N)
- `synced_version` (N) — absent means never synced

---

### `{prefix}nitc_group`

| Attribute      | Type | Role                                                                                                      |
| -------------- | ---- | --------------------------------------------------------------------------------------------------------- |
| `id`           | S    | Hash key (PK)                                                                                             |
| `nitc_type`    | S    | The NITC role this group represents (e.g. attendee, trainer, assessor)                                    |
| `nitc_tag_ids` | SS   | String set of integer tag ID strings — the SES API tags applied when exporting a participant of this type |

No GSIs. The only access pattern is `GetItem` by `id` (called from `get_nitc_group`). This is a reference/lookup table; the application never writes to it. Data is imported once at table creation time.

---

### `{prefix}trophy`

Each unit's cabinet of perpetual trophies: unit-bound badges with exactly one holder at a time, which pass from member to member as someone beats the holder. One partition per location, so the whole cabinet is one Query. Every row is worked out from periods (by the nightly run, and by a kiosk scan for the two standing records), so the table is **not audited**, like person `BadgeState`. Holder writes are conditional on `version`, so a kiosk scan and the nightly run can't both take the same trophy.

| Attribute     | Type | Role                                           |
| ------------- | ---- | ---------------------------------------------- |
| `location_id` | S    | Hash key (PK) — the unit the trophy belongs to |
| `sk`          | S    | Range key — what the row is; see below         |

No GSIs.

Three kinds of row share the partition, told apart by the `sk` prefix:

- **Holder** — `holder#<trophy_id>`: who holds the trophy now. Absent while it is vacant.
  - `trophy_id` (S), `person_id` (S) — the holder
  - `value` (N) — the holder's current score or claim, in the trophy's unit (busy days, hours, nights, sign-outs, days, weeks, days away, km)
  - `best_value` (N) — the best score or claim the holder has reached while holding it, which their reign records when it ends (a rolling lead's `value` falls as its window moves on); read as `value` when absent
  - `claimed_at` (N) — Unix seconds when the holder reached `value`
  - `reign_started_at` (N) — Unix seconds when the holder took the trophy
  - `claim_period_id` (S, optional) — for a standing record, the period the claim rests on; omitted otherwise
  - `version` (N) — starts at 1; every write of the row is conditional on it
- **Reign** — `reign#<trophy_id>#<started_at, zero-padded to 10 digits>#<person_id>`: one finished reign, written when the trophy leaves its holder, so a descending query on `reign#<trophy_id>#` lists the history newest first. The current reign is the holder row.
  - `trophy_id` (S), `person_id` (S), `value` (N) — the best score or claim the holder reached while holding it
  - `started_at` (N), `ended_at` (N) — Unix seconds
  - `end_reason` (S) — `stolen` (beaten), `aged-out` (a standing record's claim left its 365-day window), `reverted` (the period the claim rested on was deleted or changed), `left-unit` (the holder is no longer a member) or `lapsed` (a rolling lead's holder fell below the trophy's minimum)
  - `ended_by_person_id` (S, optional) — who took it; omitted when it went vacant
  - `ended_by_value` (N, optional) — the score or claim they took it with; omitted when it went vacant
- **Notice** — `notice#<person_id>#<trophy_id>#<at, zero-padded to 10 digits>`: a change a member hasn't seen yet, shown on their next kiosk scan and then deleted.
  - `person_id` (S), `trophy_id` (S)
  - `kind` (S) — `taken` (they took it) or `lost` (someone took it from them)
  - `other_person_id` (S, optional) — who they took it from, or who took it
  - `value` (N) — the winning score or claim
  - `at` (N) — Unix seconds

---

### `{prefix}ephemeral_state`

A generic key/value store with native TTL (`expires_at`). Items are namespaced by a `kind` discriminator: WebAuthn challenges and the Tally assertion ids below, among others. Kiosk set-up requests moved to `kiosk_key`; a leftover `kiosk_enroll_*` row expires within 30 minutes.


**Member settings tokens** (`kind` = `member_settings`) are the `slms_` tokens that open a member's own settings page. The `id` is `member_settings_<sha256 hex of the token>` (never the token), and `payload` is JSON `{person_id, auth_expires_at, issued_at}`. The token works until `auth_expires_at` (2 weeks for the link in a reminder or badge congratulations email, 1 day after signing in with a code), checked in code; `expires_at` is 7 days later, so TTL lag never decides. Signing out deletes the row.

**Open-period notice markers** record the automated "forgot to sign out" emails (`open_period_notice`). `open_period_notice_person_<person id>` (`kind` = `open_period_notice_person`, kept 2 days) holds JSON `{last_sent_at}` and enforces the 12-hour gap between emails to one member. `open_period_notice_period_<period id>` (`kind` = `open_period_notice`, kept 14 days, longer than the 7 days a period is considered for) holds `{sent_count, last_sent_at}`: how many of its three emails the period has had. An unreadable row blocks the email.

**Kiosk offline global marker**: `kiosk_offline_global` (`kind` = `kiosk_offline_global`, kept 30 days) holds `{newest_contact}`, the newest kiosk `last_contact` when the offline alert Lambda last raised its "no kiosk anywhere has checked in" SNS alert, so one quiet spell is alerted once. An unreadable row counts as alerted.

**Tally assertion ids** (`kind` = `tally_assertion`) record that a Tally-signed assertion (`jti`) has been used, so it can't be replayed. The `id` is `tally_assertion_jti_<sha256 hex of "<iss>|<jti>">` and `payload` is empty. The row is written with a PutItem conditional on `attribute_not_exists(id)`, so of two racing uses exactly one succeeds, and `expires_at` is the assertion's `exp` plus 60 seconds, after which the assertion would be refused as expired anyway.

---

### `{prefix}oauth_grant`

An OAuth grant: the client, the member or user it acts for, the hashed access and refresh tokens (never the tokens), `scope`, `resource`, and `access_expires_at`, `refresh_expires_at` and `expires_at` (Unix seconds; native TTL on `expires_at`).

Rows with `scope` = `tally_sign_in` come from Tally's signed assertion, not an authorization code. They name a member (`person_id`) and no user, and no refresh token was ever given out, so `refresh_expires_at` equals `access_expires_at`. `expires_at` equals `access_expires_at` too, so the row is deleted shortly after its one-hour access token expires. They are left out of connected-app and Tally sign-in listings.

---

### `{prefix}webauthn_credential`

Passkeys. Each row belongs to exactly one owner: a user (`user_id`) or, for Tally sign-in, a member (`person_id`). The owner attribute that does not apply is omitted, so each GSI is sparse and holds only its own kind of passkey.

| Attribute   | Type | Role                                                             |
| ----------- | ---- | ---------------------------------------------------------------- |
| `id`        | S    | Hash key (PK) — the credential ID, unpadded base64url            |
| `user_id`   | S    | GSI hash key (`user_id-index`) — present on a user's passkey     |
| `person_id` | S    | GSI hash key (`person_id-index`) — present on a member's passkey |

**GSIs:**

| GSI               | Hash key    | Sort key | Projection | Purpose                            |
| ----------------- | ----------- | -------- | ---------- | ---------------------------------- |
| `user_id-index`   | `user_id`   | —        | ALL        | List and count a user's passkeys   |
| `person_id-index` | `person_id` | —        | ALL        | List and count a member's passkeys |

**Non-obvious attributes (not in table definition):**

- `name` (S) — the label the owner gave it
- `passkey_json` (S) — the serialized `webauthn_rs` `Passkey`: public key and signature counter. Never returned or audited
- `created_at` (N); `last_used_at` (N, optional) — Unix seconds

---

### `{prefix}metric`

Totals for Prometheus (`api/README.md`, "Metrics (Prometheus)"), one row per series and one per member active lately, written by `seslogin-metrics-ingest` and read whole by `seslogin-metrics`. Not backed up: losing it only resets the counters, and `cli metrics backfill-activity` restores the members' rows.

| Attribute | Type | Role                                                                                    |
| --------- | ---- | --------------------------------------------------------------------------------------- |
| `id`      | S    | Hash key (PK) — `series#<metric>#<labels>`, the labels as JSON, or `member#<person id>` |

**TTL:** `expires_at`, 90 days after a series' last event, or 31 days after a member was last active.

Each batch of log lines is added in transactions whose client token is derived from the lines, so a batch delivered twice within 10 minutes counts once.

**Non-obvious attributes (not in table definition):**

- `metric` (S) — the metric's name
- `labels` (S) — JSON object of label names and values, sorted by name
- `n_<value>` (N) — the totals: `n_total` for a counter; `n_sum` and one `n_le_<bound>` per bucket (not cumulative) for a histogram
- `last_event_at` (N) — Unix seconds of the newest event in the last batch added
- `last_active_at` (N) — on a member's row, the only other attribute: Unix seconds when they last signed themselves in or out

---

### `{prefix}audit_log`

An append-only record of business database writes, shown in the admin UI. Entries are kept forever (no TTL). One item is written **per affected location** for each audited event, so a write touching two locations produces two items sharing an `event_id`.

| Attribute     | Type | Role                                                                                      |
| ------------- | ---- | ----------------------------------------------------------------------------------------- |
| `id`          | S    | Hash key (PK) — 12-char nanoid, unique per item                                           |
| `location_id` | S    | GSI hash key (`location_id-sk-index`) — absent for global entities                        |
| `scope`       | S    | GSI hash key (`scope-sk-index`) — `"all"` on exactly one item per event, otherwise absent |
| `sk`          | S    | GSI sort key — `"{ts:010}#{id}"`                                                          |

**GSIs:**

| GSI                    | Hash key      | Sort key | Projection | Purpose                                                                    |
| ---------------------- | ------------- | -------- | ---------- | -------------------------------------------------------------------------- |
| `location_id-sk-index` | `location_id` | `sk`     | ALL        | Per-location view, newest first (`ScanIndexForward = false`)               |
| `scope-sk-index`       | `scope`       | `sk`     | ALL        | All-locations view for super users, newest first, with no duplicate events |

`sk` is `ts` (Unix seconds) zero-padded to 10 digits, then `#`, then the item `id`, so lexical order equals time order and two events in the same second never collide.

Both indexes are **sparse** by design. Items for global entities (no location) carry no `location_id` and so are absent from the per-location index. `scope = "all"` is set on only one of the items written for an event, so the super-user view lists each event once even when the event was written to several locations. A `person` event is written to every unit the member belongs to (primary and `secondary_location_ids`, before and after the write; a move or directory change includes both the old and the new units).

Access patterns: per-location newest-first (`Query` on `location_id-sk-index`) and all-locations newest-first for super users (`Query` on `scope-sk-index` with `scope = "all"`), both paginated on `sk`. The base table is only read by `id`.

**Non-obvious attributes (not in table definition):**

- `ts` (N) — Unix seconds when the event happened
- `event_id` (S) — shared by every item written for the same event
- `action` (S) — `create`, `update`, `delete` or `restore`
- `entity_type` (S) — `user`, `person`, `period`, `session`, `api_token`, `location`, `category`, `nitc_group`, `nitc_tag`, `user_token`, `oauth_grant`, `webauthn_credential`, `task`, `task_list`, `note`, `note_folder`, `map_pin`, `map_layer`, `on_call_role`, `shared_contact`, `equipment`, `equipment_log_entry`, `equipment_reservation`, `calendar`, `calendar_event`, `location_share`, `asset`, `photo`, `meeting` or `agenda_item` (the Tally ones only on entries written before Tally's features were removed)
- `entity_id` (S) — ID of the entity changed
- `entity_label` (S) — human-readable name of the entity at the time; omitted when unknown
- `actor_kind` (S) — `user`, `member` (a member signed in to Tally), `session` (kiosk), `api_token`, `period_link`, `system` (a job or the CLI), `unauthenticated` or `unknown`
- `actor_id` (S) — the user/session/token ID, the person ID for `member`, the period ID for a period link, or the job name for `system`; omitted for `unauthenticated`/`unknown`
- `actor_via` (S) — `oauth_grant:<id>` (a connected app, over MCP or GraphQL), `user_token:<id>` or `oauth_client:<id>`; omitted for an ordinary web login and for actors other than users and members
- `ip` (S) — caller's IP address; omitted when unknown
- `changes` (S) — JSON array of `{"field", "before", "after"}`; a side that is absent (a create has no `before`, a cleared field has no `after`) is omitted. Secrets are never stored: a secret field that changed appears as `"[redacted]"`

---

## Known issues and risks

This section covers correctness bugs, race conditions, performance hazards, and consistency gaps in the current DynamoDB implementation (`api/src/dynamodb.rs`).

---

### Race conditions

#### `get_or_create_nitc_event_for_day` — duplicate event creation

The function reads the GSI to check for an existing event, then issues a bare `PutItem` if none is found. Two concurrent Phase 1 workers processing periods for the same location/topic/date will both see "not found" in the GSI read, both generate a different UUID, and both `PutItem` will succeed — because DynamoDB's table PK uniqueness only checks `id`, not the `(location_id, topic_date)` combination. The result is two separate `nitc_event` items for the same logical event. `get_nitc_event_for_day` will then return `Err(Integrity("Multiple nitc_events..."))` on any subsequent lookup.

The fix is to make the event ID deterministic from `(location_id, nitc_group_id, event_date)` — e.g. a UUID v5 namespaced hash — and add `ConditionExpression("attribute_not_exists(id)")` to the `PutItem`. On condition failure, re-read the item by its deterministic ID instead of re-querying the GSI.

#### `end_period` — concurrent check-out

`end_period` issues an unconditional `UpdateItem SET end_time = :now`. The caller reads the period first (to confirm it is active) and then calls `end_period`. Two concurrent check-out requests for the same member can both pass the "still active" read check and both write `end_time`. The result is idempotent (both set `end_time` to approximately the same timestamp), but the first check-out's `end_time` is silently overwritten. Adding `ConditionExpression("attribute_not_exists(end_time)")` would make the second call fail explicitly, which is easier to reason about and can be returned to the caller as a meaningful "already checked out" response.

#### `assign_period` — period re-assignment and version bump are not atomic

Phase 1 calls `set_period_nitc_event` followed by `bump_nitc_event_version` as two separate operations. If the process is killed between them, the period is assigned to the event but no SQS message is enqueued. The period has `nitc_exported_version = period.version` written at the end of `assign_period`, so `list_unsynced_nitc_period_ids_for_location` will not surface it again. The event will only sync if something else bumps its version.

The same window exists in the old-event path: `bump_nitc_event_version(old_event_id)` → `set_period_nitc_event(period_id, desired_event.id)`. If killed after the first bump but before the reassignment, the old event gets a Phase 2 run that correctly excludes the period (it hasn't been reassigned yet), but no Phase 2 runs for the new event unless something triggers it.

This is inherent to the multi-step nature of Phase 1 and is not unique to DynamoDB, but there is no compensating idempotency check in Phase 2 for the "period assigned but event version not bumped" state.

---

### Correctness bugs

All items in this section have been fixed. They are retained for historical context.

#### ~~`list_sessions(SuperOnly)` — missing key condition~~ ✓ Fixed

Was: `filter_expression("attribute_exists(super)")` with no `key_condition_expression`. Now: `key_condition_expression("super = :one")` with sentinel `"1"`.

#### ~~`create_session_super` — wrong `super` attribute type~~ ✓ Fixed

Was: `.item("super", S("y"))` but hydration read `bool_field("super")`. Now: `.item("super", S("1"))` and `TryInto<Session>` uses `string_field("super").map(|v| v == "1")`. The string type is required because DynamoDB GSI keys cannot be `Bool`.

#### ~~`create_session` — attribute name mismatch for `last_contact`~~ ✓ Fixed

Was: attribute written as `last_access`, read as `last_contact`. Now both use `last_contact`. The returned `Session` struct from `create_session`/`create_session_super` now populates `last_contact: Some(unix_time)`.

#### ~~`get_user_id_by_email` — fallback to deleted `username-index`~~ ✓ Already fixed

The function was `get_user_id_by_email` and had no `username-index` fallback in the implementation. The bug was pre-emptively resolved; no code change was needed.

#### ~~`update_period(Delete)` — hard delete~~ ✓ Already fixed

`PeriodUpdateShape::Delete` uses `UpdateItem SET deleted = :timestamp` (soft delete), matching the MySQL behaviour. No code change was needed.

#### ~~`set_period_nitc_event` — does not clear `nitc_participant_id`~~ ✓ Fixed

Was: `SET nitc_event_id = :event_id`. Now: `SET nitc_event_id = :event_id REMOVE nitc_participant_id`. Prevents stale participant IDs from surviving a period reassignment.

#### ~~`clear_period_nitc_participant` — does not clear `nitc_event_id`~~ ✓ Fixed

Was: `REMOVE nitc_participant_id SET nitc_exported_version = :v`. Now: `REMOVE nitc_participant_id, nitc_event_id SET nitc_exported_version = :v`.

#### ~~`create_category` — writes `active`, hydration reads `enabled`~~ ✓ Fixed

`create_category` and `update_category` now write `enabled`/`:enabled` consistently. `TryInto<Category>` reads `bool_field("enabled")`.

#### ~~`bump_period_version` — missing initial `version` attribute~~ ✓ Fixed

`start_period_for_person_location` and `create_period` now write `.item("version", N("1"))` explicitly. `ADD version :one` on a pre-set attribute increments correctly from 1 to 2 on the first bump, eliminating the ambiguous "unset/1" state.

---

### Performance and scale

#### `list_unsynced_nitc_period_ids_for_location` — full table Scan

The NITC export loop calls this once per location, and it issues a full `Scan` on the `period` table, applying `location_id = :loc ...` as a `FilterExpression`. DynamoDB's filter expression executes _after_ reading every page of items — the consumed capacity and latency scale with the total number of periods in the table, not with the number of periods for that location. A table with 500k periods will read all 500k, discard most, and return the relevant handful.

The fix is to use the `location_live-start_time-index` GSI with `KeyConditionExpression("location_live = :loc AND start_time >= :cutoff")`, then apply the remaining filters (`nitc_exported_version`, `end_time`) as a `FilterExpression` on the GSI query. This reduces the read to only the location's recent non-deleted periods (deleted periods are absent from the sparse index).

#### `get_person_ids_by_registration_number` and `get_person_ids_by_ses_api_person_id` — serial single-item queries

Both methods loop over the input slice and issue one `Query` per item, sequentially. For a member sync diff of 200 members, this is 200 serial round-trips. The DynamoDB equivalent is to run the queries concurrently (e.g. `futures::future::join_all`) since each Query is independent.

#### `list_users` and `list_categories` — Scans with no key filter

Both issue `Scan` with only a `FilterExpression`. These tables are small (~10s of users, ~900 categories) so the immediate cost is low, but the pattern is incorrect for any table that may grow. `list_categories` is called on every GraphQL request that resolves a category field, which amplifies the cost. Both are marked with `// TODO: do not use scan in production code`.

#### `list_locations` — Scan with filter

Same pattern as above. Locations are ~45 items. The `filter_expression("enabled = :enabled")` filters disabled locations after reading everything. Given the table size this is not a practical concern, but it scans the whole table on every `list_locations` call, including the NITC export loop which calls it once at startup.

#### ~~`get_records` — `BatchGetItem` does not retry `UnprocessedKeys`~~ ✓ Fixed

Was: the response's `UnprocessedKeys` field was never read, so any item DynamoDB deferred — under throttling, or when a response would exceed 16MB — was silently discarded and the caller saw a row that exists as if it were missing. Now: each chunk is re-requested until nothing is left unprocessed, with 50ms backoff doubling to a 1s ceiling over at most 5 attempts (~750ms total). Keys still unprocessed after that raise `Error::Infrastructure` rather than reporting the rows as absent, because `None` would be indistinguishable from "does not exist".

The 100-item-per-request limit noted here was already handled: `get_records` chunks IDs with `.chunks(100)`.

#### `list_periods_for_location` — `limit` applies before `FilterExpression`

When `only_active = true` is passed, the filter `attribute_not_exists(end_time) OR end_time = :null` is a `FilterExpression`, not a key condition. DynamoDB reads up to `limit` items from the GSI and then discards the ended ones. If the `limit` is, say, 50, and the 50 most recent periods are all ended, the response returns 0 items — even if there are active periods further in the index. Pagination would eventually find them, but the first page would be misleading. To reliably return `limit` active periods, the query must either over-fetch and trim in application code, or avoid using `FilterExpression` for `only_active` and instead rely on a sparse index (e.g. only write `end_time` when the period ends, and treat `attribute_not_exists(end_time)` as the key condition for an "active" GSI). The current behaviour is acceptable for the kiosk active-periods view because there is usually at most one active period per member and the page is small, but it is technically incorrect as a paginated interface.

---

### GSI eventual consistency

All GSI-based lookups use DynamoDB's default eventually-consistent reads. Strong consistency is not available on GSIs. This affects:

- **`get_user_id_by_name`** (`email-index`): A newly created user attempting to log in immediately after account creation may not be found. Low risk in practice since account creation and first login are rarely within milliseconds of each other.

- **`get_person_ids_by_registration_number`** (`registration_number-index`): A person record created moments before a scan-in attempt could be missed. Member creation and immediate check-in is uncommon in normal operation.

- **NITC event duplicate detection** (`location_id-topic_date-index` in `get_nitc_event_for_day`): Already called out under race conditions, but eventual consistency makes the window wider — the GSI entry for a newly created nitc_event may not be visible to a second worker for up to ~1 second after creation.

There is no mitigation for GSI eventual consistency in the current implementation. The primary table reads (`GetItem`, `BatchGetItem`) use strongly consistent reads by default when accessing the base table, so entity fetches by UUID are reliable.
