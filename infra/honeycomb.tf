# API request telemetry to Honeycomb: the `api_request` line each API Lambda logs
# (`telemetry::RequestEvent`, api/README.md "Request telemetry").
#
# API log group → subscription filter → seslogin-honeycomb (api/src/honeycomb.rs) →
# Honeycomb's batch API. Nothing is sent from the API itself, so requests never wait on it.
# When Honeycomb is down, Lambda retries twice and then drops the batch; the lines are still
# in CloudWatch.
#
# Only `api_request` lines the API marked `sampled` match the filter: a quarter of ordinary
# queries, and everything else (`telemetry::SampleReason`). They carry no names, emails, IP
# addresses or credentials; other log lines can, so never widen the pattern.

locals {
  # Blank key: no filters, so Terraform still applies without one.
  honeycomb_enabled = nonsensitive(var.honeycomb_api_key != "")

  # The API Lambdas whose events are sent. Each event's `service` is its function name.
  # Never add seslogin-honeycomb itself: it would be invoked by its own logs.
  honeycomb_api_functions = [
    aws_lambda_function.test_api.function_name,
    aws_lambda_function.qa_api.function_name,
    aws_lambda_function.preprod_api.function_name,
    aws_lambda_function.api.function_name,
  ]
}

# Deployed from the `workers` branch, like the other background Lambdas.
resource "aws_lambda_function" "honeycomb" {
  function_name = "seslogin-honeycomb"
  role          = aws_iam_role.honeycomb_lambda.arn
  runtime       = "provided.al2023"
  handler       = "bootstrap"
  timeout       = 30
  filename      = "${path.module}/placeholder.zip"

  environment {
    variables = {
      HONEYCOMB_API_KEY = var.honeycomb_api_key
    }
  }

  logging_config {
    log_format = "JSON"
  }

  lifecycle {
    ignore_changes = [filename, source_code_hash]
  }
}

# Writing its own logs is all it may do in AWS.
resource "aws_iam_role" "honeycomb_lambda" {
  name               = "seslogin-honeycomb-lambda-role"
  assume_role_policy = data.aws_iam_policy_document.lambda_assume_role.json
}

resource "aws_iam_role_policy_attachment" "honeycomb_lambda_logs" {
  role       = aws_iam_role.honeycomb_lambda.name
  policy_arn = "arn:aws:iam::aws:policy/service-role/AWSLambdaBasicExecutionRole"
}

resource "aws_lambda_permission" "honeycomb_logs" {
  for_each = toset(local.honeycomb_api_functions)

  statement_id   = "logs-${each.key}"
  action         = "lambda:InvokeFunction"
  function_name  = aws_lambda_function.honeycomb.function_name
  principal      = "logs.amazonaws.com"
  source_account = local.account_id
  source_arn     = "arn:aws:logs:${local.region}:${local.account_id}:log-group:/aws/lambda/${each.key}:*"
}

resource "aws_cloudwatch_log_subscription_filter" "honeycomb" {
  for_each = local.honeycomb_enabled ? toset(local.honeycomb_api_functions) : toset([])

  name            = "honeycomb-api-requests"
  log_group_name  = "/aws/lambda/${each.key}"
  filter_pattern  = "{ ($.log_type = \"api_request\") && ($.sampled IS TRUE) }"
  destination_arn = aws_lambda_function.honeycomb.arn

  depends_on = [aws_lambda_permission.honeycomb_logs]
}
