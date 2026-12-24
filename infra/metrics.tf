# Prometheus metrics (api/README.md, "Metrics").
#
# Prometheus is on a private network that accepts no inbound connections, so it scrapes
# seslogin-metrics, over a public Function URL with a bearer token. The token itself is
# known only to Prometheus: here, and in the Lambda, there is only its SHA-256.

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
