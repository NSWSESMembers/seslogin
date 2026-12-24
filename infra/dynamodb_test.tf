# Test copies of the prod DynamoDB tables (var.db_prefix_test = seslogin_test_*).
#
# Deliberately a *separate* duplicate of the definitions in dynamodb.tf (not a
# shared module/loop) so we can iterate on the test schema freely with zero risk
# of changes leaking to the prod tables. When a change is proven, mirror it into
# dynamodb.tf for prod.
#
# Differences from prod, on purpose, so these are a disposable sandbox:
#   - deletion_protection disabled (lets us destroy/recreate when changing keys)
#   - no point-in-time recovery (not needed for a sandbox; avoids the cost)
#   - not included in the AWS Backup plan (see backup.tf — prod tables only)
#
# These are the test environment's database: seslogin-test-api runs with
# DB_PREFIX = var.db_prefix_test, and so does local dev (`.env`). See the note at
# the bottom of this file for how test is kept off the prod tables.

resource "aws_dynamodb_table" "test_user" {
  name         = "${var.db_prefix_test}_user"
  billing_mode = "PAY_PER_REQUEST"
  hash_key     = "id"

  attribute {
    name = "id"
    type = "S"
  }
  attribute {
    name = "email"
    type = "S"
  }

  global_secondary_index {
    name = "email-index"
    key_schema {
      attribute_name = "email"
      key_type       = "HASH"
    }
    projection_type = "KEYS_ONLY"
  }
}

resource "aws_dynamodb_table" "test_category" {
  name         = "${var.db_prefix_test}_category"
  billing_mode = "PAY_PER_REQUEST"
  hash_key     = "id"

  attribute {
    name = "id"
    type = "S"
  }
  attribute {
    name = "nitc_group_id"
    type = "S"
  }

  global_secondary_index {
    name = "nitc_group_id-index"
    key_schema {
      attribute_name = "nitc_group_id"
      key_type       = "HASH"
    }
    projection_type = "ALL"
  }
}

resource "aws_dynamodb_table" "test_location" {
  name         = "${var.db_prefix_test}_location"
  billing_mode = "PAY_PER_REQUEST"
  hash_key     = "id"

  attribute {
    name = "id"
    type = "S"
  }
}

resource "aws_dynamodb_table" "test_period" {
  name         = "${var.db_prefix_test}_period"
  billing_mode = "PAY_PER_REQUEST"
  hash_key     = "id"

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
  global_secondary_index {
    name = "nitc_event_id-index"
    key_schema {
      attribute_name = "nitc_event_id"
      key_type       = "HASH"
    }
    projection_type = "ALL"
  }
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

resource "aws_dynamodb_table" "test_person" {
  name         = "${var.db_prefix_test}_person"
  billing_mode = "PAY_PER_REQUEST"
  hash_key     = "id"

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

resource "aws_dynamodb_table" "test_session" {
  name         = "${var.db_prefix_test}_session"
  billing_mode = "PAY_PER_REQUEST"
  hash_key     = "id"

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

resource "aws_dynamodb_table" "test_api_token" {
  name         = "${var.db_prefix_test}_api_token"
  billing_mode = "PAY_PER_REQUEST"
  hash_key     = "id"

  attribute {
    name = "id"
    type = "S"
  }
  attribute {
    name = "active"
    type = "N"
  }

  global_secondary_index {
    name = "active-index"
    key_schema {
      attribute_name = "active"
      key_type       = "HASH"
    }
    projection_type = "ALL"
  }
}

resource "aws_dynamodb_table" "test_nitc_group" {
  name         = "${var.db_prefix_test}_nitc_group"
  billing_mode = "PAY_PER_REQUEST"
  hash_key     = "id"

  attribute {
    name = "id"
    type = "S"
  }
}

resource "aws_dynamodb_table" "test_nitc_tag" {
  name         = "${var.db_prefix_test}_nitc_tag"
  billing_mode = "PAY_PER_REQUEST"
  hash_key     = "id"

  attribute {
    name = "id"
    type = "S"
  }
}

resource "aws_dynamodb_table" "test_nitc_event" {
  name         = "${var.db_prefix_test}_nitc_event"
  billing_mode = "PAY_PER_REQUEST"
  hash_key     = "id"

  attribute {
    name = "id"
    type = "S"
  }
  attribute {
    name = "location_id"
    type = "S"
  }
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

resource "aws_dynamodb_table" "test_login_code" {
  name         = "${var.db_prefix_test}_login_code"
  billing_mode = "PAY_PER_REQUEST"
  hash_key     = "email"

  attribute {
    name = "email"
    type = "S"
  }

  ttl {
    attribute_name = "expires_at"
    enabled        = true
  }
}

resource "aws_dynamodb_table" "test_user_token" {
  name         = "${var.db_prefix_test}_user_token"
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

resource "aws_dynamodb_table" "test_webauthn_credential" {
  name         = "${var.db_prefix_test}_webauthn_credential"
  billing_mode = "PAY_PER_REQUEST"
  hash_key     = "id"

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
# "kiosk_enroll") and WebAuthn challenge state (kind "reg"/"auth").
resource "aws_dynamodb_table" "test_ephemeral_state" {
  name         = "${var.db_prefix_test}_ephemeral_state"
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

resource "aws_dynamodb_table" "test_kiosk_key" {
  name         = "${var.db_prefix_test}_kiosk_key"
  billing_mode = "PAY_PER_REQUEST"
  hash_key     = "fingerprint"

  attribute {
    name = "fingerprint"
    type = "S"
  }

  ttl {
    attribute_name = "ttl"
    enabled        = true
  }
}

resource "aws_dynamodb_table" "test_oauth_grant" {
  name         = "${var.db_prefix_test}_oauth_grant"
  billing_mode = "PAY_PER_REQUEST"
  hash_key     = "id"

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

  global_secondary_index {
    name = "user_id-index"
    key_schema {
      attribute_name = "user_id"
      key_type       = "HASH"
    }
    projection_type = "ALL"
  }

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

# Audit log of business DB writes (mirrors prod_audit_log in dynamodb.tf).
resource "aws_dynamodb_table" "test_audit_log" {
  name         = "${var.db_prefix_test}_audit_log"
  billing_mode = "PAY_PER_REQUEST"
  hash_key     = "id"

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

resource "aws_dynamodb_table" "test_metric" {
  name         = "${var.db_prefix_test}_metric"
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

resource "aws_dynamodb_table" "test_person_unit" {
  name         = "${var.db_prefix_test}_person_unit"
  billing_mode = "PAY_PER_REQUEST"
  hash_key     = "person_id"
  range_key    = "entity_id"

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
resource "aws_dynamodb_table" "test_trophy" {
  name         = "${var.db_prefix_test}_trophy"
  billing_mode = "PAY_PER_REQUEST"
  hash_key     = "location_id"
  range_key    = "sk"

  attribute {
    name = "location_id"
    type = "S"
  }
  attribute {
    name = "sk"
    type = "S"
  }
}

# ── Test API access to the test tables ────────────────────────────────────────
# seslogin-test-api's DB_PREFIX is var.db_prefix_test, and its dynamodb-access
# policy in dynamodb.tf is scoped to ${var.db_prefix_test}* only, so the test
# environment cannot reach the prod tables. Nor can it enqueue onto prod's SQS
# queues, whose consumers (the workers Lambdas) read the prod tables: it has no
# queue URLs or SQS permissions, so member sync and NITC export are off there.
