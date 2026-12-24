variable "jwt_secret" {
  description = "JWT signing secret"
  type        = string
  sensitive   = true
}

variable "ses_api_key" {
  description = "SES API key for the external headquarters system"
  type        = string
  sensitive   = true
}

variable "ses_api_base_url" {
  description = "Base URL for the SES API"
  type        = string
}

variable "ses_intranet_search_api_key" {
  description = "Subscription key for the SES intranet contact-directory search API (used to sync member emails and location contact details)"
  type        = string
  sensitive   = true
}

variable "ses_intranet_search_api_base_url" {
  description = "Base URL for the SES intranet contact-directory search API"
  type        = string
  default     = "https://api.ses.nsw.gov.au/intranet/search"
}

variable "aws_account_id" {
  description = "AWS account ID for constructing ARNs (must be set explicitly)"
  type        = string
}

variable "aws_profile" {
  description = "AWS CLI/SSO profile Terraform uses for all providers"
  type        = string
  default     = "seslogin"
}

# Background workers (member sync, dispatcher, checker, nitc-export,
# activity-summary, location-sync) via their EventBridge schedules + SQS event
# source mappings. Set false to pause all background processing; the 3 API
# servers are unaffected.
variable "background_jobs_enabled" {
  description = "Enable the worker lambdas' schedules + SQS triggers."
  type        = bool
  default     = true
}

variable "jwt_secret_test" {
  description = "JWT signing secret for the test environment"
  type        = string
  sensitive   = true
}

variable "ses_api_key_test" {
  description = "SES API key for the test environment"
  type        = string
  sensitive   = true
}

variable "turnstile_secret_key" {
  description = "Cloudflare Turnstile secret key for the production environment"
  type        = string
  sensitive   = true
}

variable "turnstile_secret_key_test" {
  description = "Cloudflare Turnstile secret key for the test environment"
  type        = string
  sensitive   = true
}

variable "ably_api_key" {
  description = "Ably API key (`keyName:keySecret`) for publishing kiosk realtime updates and signing kiosk subscribe tokens. Shared by prod, preprod, qa and the test API. Channels are namespaced by `DB_PREFIX`, so prod, preprod and qa share the prod channel space (`kiosk:seslogin_prod:*`) and the test API, on the test tables, has its own (`kiosk:seslogin_test:*`). The key's own capability must include publish and subscribe on both `kiosk:*` (per-location period channels) and `kiosk-enroll:*` (per-key enrollment channels) — a token can only narrow a key's capability, never widen it, so a channel the key doesn't cover is refused with Ably error 40160. Optionally scope a non-prod key to its own prefix, e.g. `kiosk:seslogin_test:*` and `kiosk-enroll:seslogin_test:*`. Empty disables realtime (kiosks fall back to polling) rather than failing startup, so this is safe to leave unset before the key exists."
  type        = string
  sensitive   = true
  default     = ""
}

variable "toolbox_graphql_url" {
  description = "Toolbox's GraphQL endpoint (`https://<toolbox web domain>/graphql`), where the admin help form files tickets via `submitVerifiedTicket`. Shared by prod, preprod, qa and the test API. Empty disables the help form (the admin footer link then offers the support email instead) rather than failing startup."
  type        = string
  default     = ""
}

variable "toolbox_api_token" {
  description = "Toolbox integration token (`mta_{id}.{secret}`), minted by the support instance's owner with `createApiToken`. It authorises only `submitVerifiedTicket` for that instance. Empty disables the help form, as for `toolbox_graphql_url`."
  type        = string
  sensitive   = true
  default     = ""
}

variable "honeycomb_api_key" {
  description = "Honeycomb API key (US region) that seslogin-honeycomb sends API request events with (honeycomb.tf). All API environments share one Honeycomb environment; events say which they came from in `service`. It needs permission to send events and create datasets, and nothing else. Empty subscribes it to no logs, so nothing is sent."
  type        = string
  sensitive   = true
  default     = ""
}

variable "tally_review_sign_in" {
  description = "The App Store review account's fixed Tally sign-in code on the prod and test APIs, as `<email>:<6 digits>` (see api/README.md, \"Tally sign-in\"). Set only in the git-ignored terraform.tfvars, never committed: the repository is public. Empty means every code is random."
  type        = string
  sensitive   = true
  default     = ""
}

variable "tally_assertion_keys" {
  description = "The public keys Tally signs its sign-in assertions with, as JSON `[{\"kid\":\"...\",\"spki\":\"<base64 DER public key>\"}]`: Tally's terraform outputs `seslogin_assertion_key_id` and `seslogin_assertion_public_key`. Blank turns the assertion grant off (api/README.md, \"Tally assertion\")."
  type        = string
  default     = ""
}

variable "tally_assertion_issuer" {
  description = "The `iss` a Tally sign-in assertion must carry."
  type        = string
  default     = "https://tally.sdunster.com"
}

variable "tally_assertion_email_domains" {
  description = "Comma-separated email domains a Tally sign-in assertion may be for, matched exactly (the SES service email domains)."
  type        = string
  default     = "ses.nsw.gov.au,one.ses.nsw.gov.au,member.ses.nsw.gov.au"
}

variable "db_prefix" {
  description = "DynamoDB table name prefix for the production environment (e.g. seslogin_prod_)"
  type        = string
  default     = "seslogin_prod"
}

variable "db_prefix_test" {
  description = "DynamoDB table name prefix for the test environment (e.g. seslogin_test_)"
  type        = string
  default     = "seslogin_test"
}


variable "metrics_token_sha256" {
  description = "Hex SHA-256 of the bearer token Prometheus scrapes seslogin-metrics with (metrics.tf): `printf %s \"$TOKEN\" | shasum -a 256`. The token itself stays with Prometheus. Empty closes the endpoint and stops counting log lines."
  type        = string
  default     = ""

  validation {
    condition     = can(regex("^([0-9a-f]{64})?$", var.metrics_token_sha256))
    error_message = "Must be 64 lowercase hex digits (the token's SHA-256, not the token), or empty."
  }
}
