resource "aws_lambda_function" "kiosk_offline" {
  function_name = "seslogin-kiosk-offline"
  role          = aws_iam_role.kiosk_offline_lambda.arn
  runtime       = "provided.al2023"
  handler       = "bootstrap"
  # A scan of the session table and, rarely, a few emails: a run takes a second or
  # two. Kept well under the 5 minute schedule so two runs never overlap.
  timeout  = 120
  filename = "${path.module}/placeholder.zip"

  environment {
    variables = {
      DB_BACKEND    = "dynamodb"
      DB_PREFIX     = var.db_prefix
      SNS_TOPIC_ARN = aws_sns_topic.member_sync_alerts.arn
      # The emailed link to the kiosk's page is built from this (see
      # api/src/base_url.rs's web_base_url); unset, it would fall back to localhost.
      WEB_BASE_URL = "https://seslogin.com"
    }
  }

  logging_config {
    log_format = "JSON"
  }

  lifecycle {
    ignore_changes = [filename, source_code_hash]
  }
}
