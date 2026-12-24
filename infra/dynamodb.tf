# DynamoDB tables for seslogin, including tables and GSIs required for NITC support.
#
# Prod tables use var.db_prefix; test tables use var.db_prefix_test.
# All tables use PAY_PER_REQUEST billing (on-demand capacity).

# ── Prod tables ────────────────────────────────────────────────────────────────

resource "aws_dynamodb_table" "prod_user" {
  name                        = "${var.db_prefix}_user"
  billing_mode                = "PAY_PER_REQUEST"
  hash_key                    = "id"
  deletion_protection_enabled = true

  point_in_time_recovery {
    enabled                 = true
    recovery_period_in_days = 35
  }

  attribute {
    name = "id"
    type = "S"
  }
  attribute {
    name = "email"
    type = "S"
  }

  # username-index dropped — username login is no longer supported
  global_secondary_index {
    name = "email-index"
    key_schema {
      attribute_name = "email"
      key_type       = "HASH"
    }
    projection_type = "KEYS_ONLY"
  }
}

resource "aws_dynamodb_table" "prod_category" {
  name                        = "${var.db_prefix}_category"
  billing_mode                = "PAY_PER_REQUEST"
  hash_key                    = "id"
  deletion_protection_enabled = true

  point_in_time_recovery {
    enabled                 = true
    recovery_period_in_days = 35
  }

  attribute {
    name = "id"
    type = "S"
  }
  attribute {
    name = "nitc_group_id"
    type = "S"
  }

  # Required for get_nitc_group: find categories by NITC group ID
  global_secondary_index {
    name = "nitc_group_id-index"
    key_schema {
      attribute_name = "nitc_group_id"
      key_type       = "HASH"
    }
    projection_type = "ALL"
  }
}

resource "aws_dynamodb_table" "prod_location" {
  name                        = "${var.db_prefix}_location"
  billing_mode                = "PAY_PER_REQUEST"
  hash_key                    = "id"
  deletion_protection_enabled = true

  point_in_time_recovery {
    enabled                 = true
    recovery_period_in_days = 35
  }

  attribute {
    name = "id"
    type = "S"
  }
}

resource "aws_dynamodb_table" "prod_period" {
  name                        = "${var.db_prefix}_period"
  billing_mode                = "PAY_PER_REQUEST"
  hash_key                    = "id"
  deletion_protection_enabled = true

  point_in_time_recovery {
    enabled                 = true
    recovery_period_in_days = 35
  }

  attribute {
    name = "id"
    type = "S"
  }
  attribute {
    name = "person_id"
    type = "S"
  }
  attribute {
    name = "start_time"
    type = "N"
  }
  attribute {
    name = "nitc_event_id"
    type = "S"
  }
  attribute {
    name = "location_open"
    type = "S"
  }
  attribute {
    name = "location_live"
    type = "S"
  }

  global_secondary_index {
    name = "person_id-start_time-index"
    key_schema {
      attribute_name = "person_id"
      key_type       = "HASH"
    }
    key_schema {
      attribute_name = "start_time"
      key_type       = "RANGE"
    }
    projection_type = "ALL"
  }
  # Required for list_periods_for_nitc_event resolver
  global_secondary_index {
    name = "nitc_event_id-index"
    key_schema {
      attribute_name = "nitc_event_id"
      key_type       = "HASH"
    }
    projection_type = "ALL"
  }
  # Sparse index: only open (no end_time), non-deleted periods. Used by onlyActive=true queries.
  global_secondary_index {
    name = "location_open-start_time-index"
    key_schema {
      attribute_name = "location_open"
      key_type       = "HASH"
    }
    key_schema {
      attribute_name = "start_time"
      key_type       = "RANGE"
    }
    projection_type = "ALL"
  }
  # Sparse index: only non-deleted periods (open or closed). Used by onlyActive=false queries.
  global_secondary_index {
    name = "location_live-start_time-index"
    key_schema {
      attribute_name = "location_live"
      key_type       = "HASH"
    }
    key_schema {
      attribute_name = "start_time"
      key_type       = "RANGE"
    }
    projection_type = "ALL"
  }
}

resource "aws_dynamodb_table" "prod_person" {
  name                        = "${var.db_prefix}_person"
  billing_mode                = "PAY_PER_REQUEST"
  hash_key                    = "id"
  deletion_protection_enabled = true

  point_in_time_recovery {
    enabled                 = true
    recovery_period_in_days = 35
  }

  attribute {
    name = "id"
    type = "S"
  }
  attribute {
    name = "location_id"
    type = "S"
  }
  attribute {
    name = "registration_number"
    type = "S"
  }
  attribute {
    name = "ses_api_person_id"
    type = "S"
  }
  attribute {
    name = "email_key"
    type = "S"
  }

  global_secondary_index {
    name = "location_id-index"
    key_schema {
      attribute_name = "location_id"
      key_type       = "HASH"
    }
    projection_type = "ALL"
  }
  global_secondary_index {
    name = "registration_number-index"
    key_schema {
      attribute_name = "registration_number"
      key_type       = "HASH"
    }
    projection_type = "KEYS_ONLY"
  }
  # Used by get_person_ids_by_ses_api_person_id
  global_secondary_index {
    name = "ses_api_person_id-index"
    key_schema {
      attribute_name = "ses_api_person_id"
      key_type       = "HASH"
    }
    projection_type = "KEYS_ONLY"
  }
  # Tally sign-in: email -> member. Sparse: only people with an email. See SCHEMA.md.
  global_secondary_index {
    name = "email_key-index"
    key_schema {
      attribute_name = "email_key"
      key_type       = "HASH"
    }
    projection_type = "KEYS_ONLY"
  }
}

resource "aws_dynamodb_table" "prod_session" {
  name                        = "${var.db_prefix}_session"
  billing_mode                = "PAY_PER_REQUEST"
  hash_key                    = "id"
  deletion_protection_enabled = true

  point_in_time_recovery {
    enabled                 = true
    recovery_period_in_days = 35
  }

  attribute {
    name = "id"
    type = "S"
  }
  attribute {
    name = "location_id"
    type = "S"
  }
  attribute {
    name = "active"
    type = "N"
  }

  global_secondary_index {
    name = "active-location_id-index"
    key_schema {
      attribute_name = "active"
      key_type       = "HASH"
    }
    key_schema {
      attribute_name = "location_id"
      key_type       = "RANGE"
    }
    projection_type = "ALL"
  }
}

resource "aws_dynamodb_table" "prod_api_token" {
  name                        = "${var.db_prefix}_api_token"
  billing_mode                = "PAY_PER_REQUEST"
  hash_key                    = "id"
  deletion_protection_enabled = true

  point_in_time_recovery {
    enabled                 = true
    recovery_period_in_days = 35
  }

  attribute {
    name = "id"
    type = "S"
  }
  attribute {
    name = "active"
    type = "N"
  }

  # Sparse index for listing live (non-revoked) tokens in the admin UI.
  # `active` is set to "1" on creation and REMOVEd on revoke, so the GSI stays sparse.
  global_secondary_index {
    name = "active-index"
    key_schema {
      attribute_name = "active"
      key_type       = "HASH"
    }
    projection_type = "ALL"
  }
}

resource "aws_dynamodb_table" "prod_nitc_group" {
  name                        = "${var.db_prefix}_nitc_group"
  billing_mode                = "PAY_PER_REQUEST"
  hash_key                    = "id"
  deletion_protection_enabled = true

  point_in_time_recovery {
    enabled                 = true
    recovery_period_in_days = 35
  }

  attribute {
    name = "id"
    type = "S"
  }
}

resource "aws_dynamodb_table" "prod_nitc_tag" {
  name                        = "${var.db_prefix}_nitc_tag"
  billing_mode                = "PAY_PER_REQUEST"
  hash_key                    = "id"
  deletion_protection_enabled = true

  point_in_time_recovery {
    enabled                 = true
    recovery_period_in_days = 35
  }

  attribute {
    name = "id"
    type = "S"
  }
}

resource "aws_dynamodb_table" "prod_nitc_event" {
  name                        = "${var.db_prefix}_nitc_event"
  billing_mode                = "PAY_PER_REQUEST"
  hash_key                    = "id"
  deletion_protection_enabled = true

  point_in_time_recovery {
    enabled                 = true
    recovery_period_in_days = 35
  }

  attribute {
    name = "id"
    type = "S"
  }
  attribute {
    name = "location_id"
    type = "S"
  }
  # Composite sort key: "{nitc_topic_group_id}#{event_date}" e.g. "42#2026-05-01"
  # Enables exact-match and begins_with queries for a given location+topic_group
  attribute {
    name = "topic_date"
    type = "S"
  }

  global_secondary_index {
    name = "location_id-topic_date-index"
    key_schema {
      attribute_name = "location_id"
      key_type       = "HASH"
    }
    key_schema {
      attribute_name = "topic_date"
      key_type       = "RANGE"
    }
    projection_type = "ALL"
  }
}

resource "aws_dynamodb_table" "prod_login_code" {
  name         = "${var.db_prefix}_login_code"
  billing_mode = "PAY_PER_REQUEST"
  hash_key     = "email"

  deletion_protection_enabled = true

  point_in_time_recovery {
    enabled                 = true
    recovery_period_in_days = 35
  }

  attribute {
    name = "email"
    type = "S"
  }

  ttl {
    attribute_name = "expires_at"
    enabled        = true
  }
}

resource "aws_dynamodb_table" "prod_user_token" {
  name         = "${var.db_prefix}_user_token"
  billing_mode = "PAY_PER_REQUEST"
  hash_key     = "id"

  deletion_protection_enabled = true

  point_in_time_recovery {
    enabled                 = true
    recovery_period_in_days = 35
  }

  attribute {
    name = "id"
    type = "S"
  }

  # `expires_at` slides forward on each use (`TouchLastUsed`), so only tokens
  # left unused past their lifetime are removed. Deletion is lazy (often up to
  # a couple of days late); auth rejects expired tokens itself regardless.
  ttl {
    attribute_name = "expires_at"
    enabled        = true
  }
}

resource "aws_dynamodb_table" "prod_webauthn_credential" {
  name         = "${var.db_prefix}_webauthn_credential"
  billing_mode = "PAY_PER_REQUEST"
  hash_key     = "id"

  deletion_protection_enabled = true

  point_in_time_recovery {
    enabled                 = true
    recovery_period_in_days = 35
  }

  attribute {
    name = "id"
    type = "S"
  }
  attribute {
    name = "user_id"
    type = "S"
  }
  attribute {
    name = "person_id"
    type = "S"
  }

  # Used to list / count a user's passkeys in the admin UI.
  global_secondary_index {
    name = "user_id-index"
    key_schema {
      attribute_name = "user_id"
      key_type       = "HASH"
    }
    projection_type = "ALL"
  }

  # Used to list / count a member's passkeys (Tally). A row has exactly one of
  # user_id and person_id, so each index only holds its own kind of passkey.
  global_secondary_index {
    name = "person_id-index"
    key_schema {
      attribute_name = "person_id"
      key_type       = "HASH"
    }
    projection_type = "ALL"
  }
}

# Generic ephemeral key/value store with native TTL. Items are namespaced by a
# `kind` discriminator and carry an opaque JSON `payload`; `expires_at` drives
# DynamoDB TTL auto-deletion. Backs kiosk public-key enrollment (kind
# "kiosk_enroll") and WebAuthn challenge state (kind "reg"/"auth"), the latter
# migrated off the former prod_webauthn_state table.
resource "aws_dynamodb_table" "prod_ephemeral_state" {
  name         = "${var.db_prefix}_ephemeral_state"
  billing_mode = "PAY_PER_REQUEST"
  hash_key     = "id"

  deletion_protection_enabled = true

  point_in_time_recovery {
    enabled                 = true
    recovery_period_in_days = 35
  }

  attribute {
    name = "id"
    type = "S"
  }

  ttl {
    attribute_name = "expires_at"
    enabled        = true
  }
}

resource "aws_dynamodb_table" "prod_kiosk_key" {
  # One row per kiosk device key: which session it is bound to, and whether the
  # device is asking to be set up. See SCHEMA.md.
  name         = "${var.db_prefix}_kiosk_key"
  billing_mode = "PAY_PER_REQUEST"
  hash_key     = "fingerprint"

  deletion_protection_enabled = true

  point_in_time_recovery {
    enabled                 = true
    recovery_period_in_days = 35
  }

  attribute {
    name = "fingerprint"
    type = "S"
  }

  # Set only on unbound rows, so a request nobody acted on disappears.
  ttl {
    attribute_name = "ttl"
    enabled        = true
  }
}

resource "aws_dynamodb_table" "prod_oauth_grant" {
  name         = "${var.db_prefix}_oauth_grant"
  billing_mode = "PAY_PER_REQUEST"
  hash_key     = "id"

  deletion_protection_enabled = true

  point_in_time_recovery {
    enabled                 = true
    recovery_period_in_days = 35
  }

  attribute {
    name = "id"
    type = "S"
  }
  attribute {
    name = "user_id"
    type = "S"
  }
  attribute {
    name = "person_id"
    type = "S"
  }

  # Backs the "connected apps" list (a user's own grants).
  global_secondary_index {
    name = "user_id-index"
    key_schema {
      attribute_name = "user_id"
      key_type       = "HASH"
    }
    projection_type = "ALL"
  }

  # A member's Tally sign-ins (grants naming a member), including those with no user.
  global_secondary_index {
    name = "person_id-index"
    key_schema {
      attribute_name = "person_id"
      key_type       = "HASH"
    }
    projection_type = "ALL"
  }

  ttl {
    attribute_name = "expires_at"
    enabled        = true
  }
}

# Audit log of business DB writes (one item per affected location per event).
# Entries are kept forever (no TTL). `sk` is "{ts:010}#{id}" so lexical order is
# time order.
resource "aws_dynamodb_table" "prod_audit_log" {
  name         = "${var.db_prefix}_audit_log"
  billing_mode = "PAY_PER_REQUEST"
  hash_key     = "id"

  deletion_protection_enabled = true

  point_in_time_recovery {
    enabled                 = true
    recovery_period_in_days = 35
  }

  attribute {
    name = "id"
    type = "S"
  }
  attribute {
    name = "location_id"
    type = "S"
  }
  attribute {
    name = "scope"
    type = "S"
  }
  attribute {
    name = "sk"
    type = "S"
  }

  # Per-location view. Items for global entities have no location_id, so they
  # are absent from this index (sparse).
  global_secondary_index {
    name = "location_id-sk-index"
    key_schema {
      attribute_name = "location_id"
      key_type       = "HASH"
    }
    key_schema {
      attribute_name = "sk"
      key_type       = "RANGE"
    }
    projection_type = "ALL"
  }
  # Sparse index: `scope = "all"` is set on exactly one item per audited event,
  # giving super users an all-locations view without duplicates.
  global_secondary_index {
    name = "scope-sk-index"
    key_schema {
      attribute_name = "scope"
      key_type       = "HASH"
    }
    key_schema {
      attribute_name = "sk"
      key_type       = "RANGE"
    }
    projection_type = "ALL"
  }
}

# Totals for Prometheus (metrics.tf). See SCHEMA.md. Not backed up: losing it resets the
# counters, which Prometheus copes with.
resource "aws_dynamodb_table" "prod_metric" {
  name         = "${var.db_prefix}_metric"
  billing_mode = "PAY_PER_REQUEST"
  hash_key     = "id"

  attribute {
    name = "id"
    type = "S"
  }

  ttl {
    attribute_name = "expires_at"
    enabled        = true
  }
}

# One row per (member, SES directory entity) the member is assigned to, written
# by directory sync. See SCHEMA.md.
resource "aws_dynamodb_table" "prod_person_unit" {
  name         = "${var.db_prefix}_person_unit"
  billing_mode = "PAY_PER_REQUEST"
  hash_key     = "person_id"
  range_key    = "entity_id"

  deletion_protection_enabled = true

  point_in_time_recovery {
    enabled                 = true
    recovery_period_in_days = 35
  }

  attribute {
    name = "person_id"
    type = "S"
  }
  attribute {
    name = "entity_id"
    type = "S"
  }
  attribute {
    name = "location_id"
    type = "S"
  }

  # Sparse: only assignments to an entity that is one of our locations carry a
  # location_id. Nothing reads it yet; it is for per-unit membership views.
  global_secondary_index {
    name = "location_id-index"
    key_schema {
      attribute_name = "location_id"
      key_type       = "HASH"
    }
    projection_type = "ALL"
  }
}

# Perpetual trophies: each unit's trophy cabinet, one partition per location. The
# current holder of each trophy (sk holder#<trophy_id>), each finished reign
# (reign#<trophy_id>#<started_at>#<person_id>) and the "while you were away"
# notices waiting for a member's next kiosk scan (notice#<person_id>#...). All of
# it is worked out from periods, so the table is not audited.
resource "aws_dynamodb_table" "prod_trophy" {
  name         = "${var.db_prefix}_trophy"
  billing_mode = "PAY_PER_REQUEST"
  hash_key     = "location_id"
  range_key    = "sk"

  deletion_protection_enabled = true

  point_in_time_recovery {
    enabled                 = true
    recovery_period_in_days = 35
  }

  attribute {
    name = "location_id"
    type = "S"
  }
  attribute {
    name = "sk"
    type = "S"
  }
}

# ── Integration test tables ───────────────────────────────────────────────────
# Disposable fixture for the pagination end-to-end integration test.
# No deletion protection / PITR — data is regenerated by infra/seed_test_pagination.py.

resource "aws_dynamodb_table" "test_pagination" {
  name         = "${var.db_prefix_test}_test_pagination"
  billing_mode = "PAY_PER_REQUEST"
  hash_key     = "id"

  attribute {
    name = "id"
    type = "S"
  }
  attribute {
    name = "group_id"
    type = "N"
  }
  attribute {
    name = "number"
    type = "N"
  }

  global_secondary_index {
    name = "group_id-number-index"
    key_schema {
      attribute_name = "group_id"
      key_type       = "HASH"
    }
    key_schema {
      attribute_name = "number"
      key_type       = "RANGE"
    }
    projection_type = "ALL"
  }
}

# ── IAM: DynamoDB access policies ─────────────────────────────────────────────
# Added to each Lambda role so they can access DynamoDB (DB_BACKEND=dynamodb).

locals {
  dynamodb_actions = [
    "dynamodb:GetItem",
    "dynamodb:PutItem",
    "dynamodb:UpdateItem",
    "dynamodb:DeleteItem",
    "dynamodb:BatchGetItem",
    "dynamodb:BatchWriteItem",
    "dynamodb:Query",
    "dynamodb:Scan",
    "dynamodb:ConditionCheckItem",
  ]
}

resource "aws_iam_role_policy" "api_lambda_dynamodb" {
  name = "dynamodb-access"
  role = aws_iam_role.api_lambda.id

  policy = jsonencode({
    Version = "2012-10-17"
    Statement = [{
      Effect = "Allow"
      Action = local.dynamodb_actions
      Resource = [
        "arn:aws:dynamodb:${local.region}:${local.account_id}:table/${var.db_prefix}*",
        "arn:aws:dynamodb:${local.region}:${local.account_id}:table/${var.db_prefix}*/index/*",
      ]
    }]
  })
}

resource "aws_iam_role_policy" "test_api_lambda_dynamodb" {
  name = "dynamodb-access"
  role = aws_iam_role.test_api_lambda.id

  # The test tables only: test.seslogin.com must not be able to reach prod data.
  policy = jsonencode({
    Version = "2012-10-17"
    Statement = [{
      Effect = "Allow"
      Action = local.dynamodb_actions
      Resource = [
        "arn:aws:dynamodb:${local.region}:${local.account_id}:table/${var.db_prefix_test}*",
        "arn:aws:dynamodb:${local.region}:${local.account_id}:table/${var.db_prefix_test}*/index/*",
      ]
    }]
  })
}

resource "aws_iam_role_policy" "preprod_api_lambda_dynamodb" {
  name = "dynamodb-access"
  role = aws_iam_role.preprod_api_lambda.id

  policy = jsonencode({
    Version = "2012-10-17"
    Statement = [{
      Effect = "Allow"
      Action = local.dynamodb_actions
      Resource = [
        "arn:aws:dynamodb:${local.region}:${local.account_id}:table/${var.db_prefix}*",
        "arn:aws:dynamodb:${local.region}:${local.account_id}:table/${var.db_prefix}*/index/*",
      ]
    }]
  })
}

resource "aws_iam_role_policy" "qa_api_lambda_dynamodb" {
  name = "dynamodb-access"
  role = aws_iam_role.qa_api_lambda.id

  policy = jsonencode({
    Version = "2012-10-17"
    Statement = [{
      Effect = "Allow"
      Action = local.dynamodb_actions
      Resource = [
        "arn:aws:dynamodb:${local.region}:${local.account_id}:table/${var.db_prefix}*",
        "arn:aws:dynamodb:${local.region}:${local.account_id}:table/${var.db_prefix}*/index/*",
      ]
    }]
  })
}

resource "aws_iam_role_policy" "dispatcher_lambda_dynamodb" {
  name = "dynamodb-access"
  role = aws_iam_role.dispatcher_lambda.id

  policy = jsonencode({
    Version = "2012-10-17"
    Statement = [{
      Effect = "Allow"
      Action = local.dynamodb_actions
      Resource = [
        "arn:aws:dynamodb:${local.region}:${local.account_id}:table/${var.db_prefix}*",
        "arn:aws:dynamodb:${local.region}:${local.account_id}:table/${var.db_prefix}*/index/*",
      ]
    }]
  })
}

resource "aws_iam_role_policy" "sync_lambda_dynamodb" {
  name = "dynamodb-access"
  role = aws_iam_role.sync_lambda.id

  policy = jsonencode({
    Version = "2012-10-17"
    Statement = [{
      Effect = "Allow"
      Action = local.dynamodb_actions
      Resource = [
        "arn:aws:dynamodb:${local.region}:${local.account_id}:table/${var.db_prefix}*",
        "arn:aws:dynamodb:${local.region}:${local.account_id}:table/${var.db_prefix}*/index/*",
      ]
    }]
  })
}

resource "aws_iam_role_policy" "checker_lambda_dynamodb" {
  name = "dynamodb-access"
  role = aws_iam_role.checker_lambda.id

  policy = jsonencode({
    Version = "2012-10-17"
    Statement = [{
      Effect = "Allow"
      Action = local.dynamodb_actions
      Resource = [
        "arn:aws:dynamodb:${local.region}:${local.account_id}:table/${var.db_prefix}*",
        "arn:aws:dynamodb:${local.region}:${local.account_id}:table/${var.db_prefix}*/index/*",
      ]
    }]
  })
}

resource "aws_iam_role_policy" "open_period_notice_lambda_dynamodb" {
  name = "dynamodb-access"
  role = aws_iam_role.open_period_notice_lambda.id

  policy = jsonencode({
    Version = "2012-10-17"
    Statement = [{
      Effect = "Allow"
      Action = local.dynamodb_actions
      Resource = [
        "arn:aws:dynamodb:${local.region}:${local.account_id}:table/${var.db_prefix}*",
        "arn:aws:dynamodb:${local.region}:${local.account_id}:table/${var.db_prefix}*/index/*",
      ]
    }]
  })
}

resource "aws_iam_role_policy" "kiosk_offline_lambda_dynamodb" {
  name = "dynamodb-access"
  role = aws_iam_role.kiosk_offline_lambda.id

  policy = jsonencode({
    Version = "2012-10-17"
    Statement = [{
      Effect = "Allow"
      Action = local.dynamodb_actions
      Resource = [
        "arn:aws:dynamodb:${local.region}:${local.account_id}:table/${var.db_prefix}*",
        "arn:aws:dynamodb:${local.region}:${local.account_id}:table/${var.db_prefix}*/index/*",
      ]
    }]
  })
}

resource "aws_iam_role_policy" "nitc_export_lambda_dynamodb" {
  name = "dynamodb-access"
  role = aws_iam_role.nitc_export_lambda.id

  policy = jsonencode({
    Version = "2012-10-17"
    Statement = [{
      Effect = "Allow"
      Action = local.dynamodb_actions
      Resource = [
        "arn:aws:dynamodb:${local.region}:${local.account_id}:table/${var.db_prefix}*",
        "arn:aws:dynamodb:${local.region}:${local.account_id}:table/${var.db_prefix}*/index/*",
      ]
    }]
  })
}

resource "aws_iam_role_policy" "activity_summary_lambda_dynamodb" {
  name = "dynamodb"
  role = aws_iam_role.activity_summary_lambda.id

  policy = jsonencode({
    Version = "2012-10-17"
    Statement = [{
      Effect = "Allow"
      Action = local.dynamodb_actions
      Resource = [
        "arn:aws:dynamodb:${local.region}:${local.account_id}:table/${var.db_prefix}*",
        "arn:aws:dynamodb:${local.region}:${local.account_id}:table/${var.db_prefix}*/index/*",
      ]
    }]
  })
}

# Read-only: the change digest reads the audit log (by location), the user list
# and location names, and writes nothing.
resource "aws_iam_role_policy" "change_digest_lambda_dynamodb" {
  name = "dynamodb"
  role = aws_iam_role.change_digest_lambda.id

  policy = jsonencode({
    Version = "2012-10-17"
    Statement = [{
      Effect = "Allow"
      Action = [
        "dynamodb:GetItem",
        "dynamodb:BatchGetItem",
        "dynamodb:Query",
        "dynamodb:Scan",
      ]
      Resource = [
        aws_dynamodb_table.prod_audit_log.arn,
        "${aws_dynamodb_table.prod_audit_log.arn}/index/location_id-sk-index",
        "arn:aws:dynamodb:${local.region}:${local.account_id}:table/${var.db_prefix}_user",
        "arn:aws:dynamodb:${local.region}:${local.account_id}:table/${var.db_prefix}_location",
      ]
    }]
  })
}

resource "aws_iam_role_policy" "badge_nightly_lambda_dynamodb" {
  name = "dynamodb"
  role = aws_iam_role.badge_nightly_lambda.id

  policy = jsonencode({
    Version = "2012-10-17"
    Statement = [{
      Effect = "Allow"
      Action = local.dynamodb_actions
      Resource = [
        "arn:aws:dynamodb:${local.region}:${local.account_id}:table/${var.db_prefix}*",
        "arn:aws:dynamodb:${local.region}:${local.account_id}:table/${var.db_prefix}*/index/*",
      ]
    }]
  })
}

resource "aws_iam_role_policy" "badge_digest_lambda_dynamodb" {
  name = "dynamodb"
  role = aws_iam_role.badge_digest_lambda.id

  policy = jsonencode({
    Version = "2012-10-17"
    Statement = [{
      Effect = "Allow"
      Action = local.dynamodb_actions
      Resource = [
        "arn:aws:dynamodb:${local.region}:${local.account_id}:table/${var.db_prefix}*",
        "arn:aws:dynamodb:${local.region}:${local.account_id}:table/${var.db_prefix}*/index/*",
      ]
    }]
  })
}

resource "aws_iam_role_policy" "sync_locations_lambda_dynamodb" {
  name = "dynamodb"
  role = aws_iam_role.sync_locations_lambda.id

  policy = jsonencode({
    Version = "2012-10-17"
    Statement = [{
      Effect = "Allow"
      Action = local.dynamodb_actions
      Resource = [
        "arn:aws:dynamodb:${local.region}:${local.account_id}:table/${var.db_prefix}*",
        "arn:aws:dynamodb:${local.region}:${local.account_id}:table/${var.db_prefix}*/index/*",
      ]
    }]
  })
}

resource "aws_iam_role_policy" "sync_directory_lambda_dynamodb" {
  name = "dynamodb"
  role = aws_iam_role.sync_directory_lambda.id

  policy = jsonencode({
    Version = "2012-10-17"
    Statement = [{
      Effect = "Allow"
      Action = local.dynamodb_actions
      Resource = [
        "arn:aws:dynamodb:${local.region}:${local.account_id}:table/${var.db_prefix}*",
        "arn:aws:dynamodb:${local.region}:${local.account_id}:table/${var.db_prefix}*/index/*",
      ]
    }]
  })
}
