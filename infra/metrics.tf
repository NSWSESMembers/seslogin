# Prometheus metrics (api/README.md, "Metrics").
#
# Prometheus is on a private network that accepts no inbound connections, so it scrapes
# seslogin-metrics, over a public Function URL with a bearer token. The token itself is
# known only to Prometheus: here, and in the Lambda, there is only its SHA-256.
#
# What has happened (API requests, sign-ins and so on) is counted from log lines:
#
# log group → subscription filter → seslogin-metrics-ingest → the metric table
#
# so nothing that serves a request waits on it. Prometheus reads the totals from the table
# through seslogin-metrics. A batch that fails is retried twice by Lambda, then lost.

locals {
  # No token, no reader: don't count either. Nor could the filters be created before the
  # Lambda has code to run.
  metrics_enabled = nonsensitive(var.metrics_token_sha256 != "")

  # The log groups counted, by Lambda name: those on the production tables. CloudWatch
  # allows two filters per log group and honeycomb.tf has the other on each API's, so there
  # is no room for a third. Never add seslogin-metrics-ingest or seslogin-metrics: ingest
  # would be invoked by its own work.
  metrics_functions = [
    aws_lambda_function.qa_api.function_name,
    aws_lambda_function.preprod_api.function_name,
    aws_lambda_function.api.function_name,
    # Every worker job (api/src/job.rs).
    aws_lambda_function.activity_summary.function_name,
    aws_lambda_function.badge_congrats.function_name,
    aws_lambda_function.badge_digest.function_name,
    aws_lambda_function.badge_nightly.function_name,
    aws_lambda_function.change_digest.function_name,
    aws_lambda_function.checker.function_name,
    aws_lambda_function.dispatcher.function_name,
    aws_lambda_function.kiosk_offline.function_name,
    aws_lambda_function.nitc_export.function_name,
    aws_lambda_function.open_period_notice.function_name,
    aws_lambda_function.sync_directory.function_name,
    aws_lambda_function.sync_locations.function_name,
    aws_lambda_function.sync_members.function_name,
  ]
}

# Deployed from the `workers` branch, like the other background Lambdas.
resource "aws_lambda_function" "metrics" {
  function_name = "seslogin-metrics"
  role          = aws_iam_role.metrics_lambda.arn
  runtime       = "provided.al2023"
  handler       = "bootstrap"
  timeout       = 30
  memory_size   = 256
  filename      = "${path.module}/placeholder.zip"

  environment {
    variables = {
      DB_PREFIX            = var.db_prefix
      METRICS_TOKEN_SHA256 = var.metrics_token_sha256
      METRICS_QUEUE_URLS = join(",", [
        aws_sqs_queue.member_sync.url,
        aws_sqs_queue.member_sync_dlq.url,
        aws_sqs_queue.nitc_export.url,
        aws_sqs_queue.nitc_export_dlq.url,
      ])
    }
  }

  logging_config {
    log_format = "JSON"
  }

  lifecycle {
    ignore_changes = [filename, source_code_hash]
  }
}

resource "aws_lambda_function_url" "metrics" {
  function_name      = aws_lambda_function.metrics.function_name
  authorization_type = "NONE"
}

# A public URL needs this grant as well as InvokeFunctionUrl; see
# lambda_url_permissions.tf.
resource "aws_lambda_permission" "metrics_url_invoke" {
  statement_id  = "FunctionURLAllowInvokeAction"
  action        = "lambda:InvokeFunction"
  function_name = aws_lambda_function.metrics.function_name
  principal     = "*"
}

resource "aws_iam_role" "metrics_lambda" {
  name               = "seslogin-metrics-lambda-role"
  assume_role_policy = data.aws_iam_policy_document.lambda_assume_role.json
}

resource "aws_iam_role_policy_attachment" "metrics_lambda_logs" {
  role       = aws_iam_role.metrics_lambda.name
  policy_arn = "arn:aws:iam::aws:policy/service-role/AWSLambdaBasicExecutionRole"
}

# It faces the internet, so it can read only what it reports on, and write nothing.
resource "aws_iam_role_policy" "metrics_lambda_dynamodb" {
  name = "dynamodb"
  role = aws_iam_role.metrics_lambda.id

  policy = jsonencode({
    Version = "2012-10-17"
    Statement = [{
      Effect = "Allow"
      Action = ["dynamodb:Scan"]
      Resource = [
        aws_dynamodb_table.prod_location.arn,
        aws_dynamodb_table.prod_session.arn,
        aws_dynamodb_table.prod_metric.arn,
        # Open periods only, not the table.
        "${aws_dynamodb_table.prod_period.arn}/index/location_open-start_time-index",
      ]
    }]
  })
}

resource "aws_iam_role_policy" "metrics_lambda_sqs" {
  name = "sqs-depth"
  role = aws_iam_role.metrics_lambda.id

  policy = jsonencode({
    Version = "2012-10-17"
    Statement = [{
      Effect = "Allow"
      Action = ["sqs:GetQueueAttributes"]
      Resource = [
        aws_sqs_queue.member_sync.arn,
        aws_sqs_queue.member_sync_dlq.arn,
        aws_sqs_queue.nitc_export.arn,
        aws_sqs_queue.nitc_export_dlq.arn,
      ]
    }]
  })
}

# ── Counting log lines ───────────────────────────────────────────────────────

# Deployed from the `workers` branch too.
resource "aws_lambda_function" "metrics_ingest" {
  function_name = "seslogin-metrics-ingest"
  role          = aws_iam_role.metrics_ingest_lambda.arn
  runtime       = "provided.al2023"
  handler       = "bootstrap"
  timeout       = 60
  filename      = "${path.module}/placeholder.zip"

  environment {
    variables = {
      DB_PREFIX = var.db_prefix
    }
  }

  logging_config {
    log_format = "JSON"
  }

  lifecycle {
    ignore_changes = [filename, source_code_hash]
  }
}

resource "aws_iam_role" "metrics_ingest_lambda" {
  name               = "seslogin-metrics-ingest-lambda-role"
  assume_role_policy = data.aws_iam_policy_document.lambda_assume_role.json
}

resource "aws_iam_role_policy_attachment" "metrics_ingest_lambda_logs" {
  role       = aws_iam_role.metrics_ingest_lambda.name
  policy_arn = "arn:aws:iam::aws:policy/service-role/AWSLambdaBasicExecutionRole"
}

resource "aws_iam_role_policy" "metrics_ingest_lambda_dynamodb" {
  name = "dynamodb"
  role = aws_iam_role.metrics_ingest_lambda.id

  policy = jsonencode({
    Version = "2012-10-17"
    Statement = [{
      Effect   = "Allow"
      Action   = ["dynamodb:UpdateItem"]
      Resource = [aws_dynamodb_table.prod_metric.arn]
    }]
  })
}

resource "aws_lambda_permission" "metrics_ingest_logs" {
  for_each = toset(local.metrics_functions)

  statement_id   = "logs-${each.key}"
  action         = "lambda:InvokeFunction"
  function_name  = aws_lambda_function.metrics_ingest.function_name
  principal      = "logs.amazonaws.com"
  source_account = local.account_id
  source_arn     = "arn:aws:logs:${local.region}:${local.account_id}:log-group:/aws/lambda/${each.key}:*"
}

resource "aws_cloudwatch_log_subscription_filter" "metrics" {
  for_each = local.metrics_enabled ? toset(local.metrics_functions) : toset([])

  name            = "metrics"
  log_group_name  = "/aws/lambda/${each.key}"
  filter_pattern  = "{ ($.log_type = \"api_request\") || ($.log_type = \"metric\") }"
  destination_arn = aws_lambda_function.metrics_ingest.arn

  depends_on = [aws_lambda_permission.metrics_ingest_logs]
}

# What became of each email (ses_events.tf). Every environment's are here; ingest skips
# those from test.
resource "aws_lambda_permission" "metrics_ingest_ses_events" {
  statement_id   = "logs-ses-events"
  action         = "lambda:InvokeFunction"
  function_name  = aws_lambda_function.metrics_ingest.function_name
  principal      = "logs.amazonaws.com"
  source_account = local.account_id
  source_arn     = "${aws_cloudwatch_log_group.ses_events.arn}:*"
}

resource "aws_cloudwatch_log_subscription_filter" "metrics_ses_events" {
  count = local.metrics_enabled ? 1 : 0

  name            = "metrics"
  log_group_name  = aws_cloudwatch_log_group.ses_events.name
  filter_pattern  = "{ $.source = \"aws.ses\" }"
  destination_arn = aws_lambda_function.metrics_ingest.arn

  depends_on = [aws_lambda_permission.metrics_ingest_ses_events]
}
