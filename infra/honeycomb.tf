# API request telemetry to Honeycomb: the `api_request` line each API Lambda logs
# (`telemetry::RequestEvent`, api/README.md "Request telemetry"), one event per request.
#
# API log group → subscription filter → Firehose → Honeycomb's Firehose endpoint.
# Nothing is sent from the API itself, so requests never wait on it: if Honeycomb is
# down, Firehose retries for a few minutes and then writes the batch to S3.
#
# Only `api_request` lines the API marked `sampled` match the filter: a quarter of ordinary
# queries, and everything else (`telemetry::SampleReason`). They carry no names, emails, IP
# addresses or credentials; other log lines can, so never widen the pattern.

locals {
  # Blank key: no stream and no filters, so Terraform still applies without one.
  honeycomb_enabled = nonsensitive(var.honeycomb_api_key != "")

  # The API Lambdas whose events are sent. Each event's `service` is its function name.
  honeycomb_api_functions = [
    aws_lambda_function.test_api.function_name,
  ]
}

# Batches Honeycomb didn't accept, each with the error it gave. Nothing reads them back;
# they are for finding out what went wrong.
resource "aws_s3_bucket" "honeycomb_failed" {
  bucket = "seslogin-honeycomb-failed-${local.account_id}"
}

resource "aws_s3_bucket_public_access_block" "honeycomb_failed" {
  bucket                  = aws_s3_bucket.honeycomb_failed.id
  block_public_acls       = true
  ignore_public_acls      = true
  block_public_policy     = true
  restrict_public_buckets = true
}

resource "aws_s3_bucket_lifecycle_configuration" "honeycomb_failed" {
  bucket = aws_s3_bucket.honeycomb_failed.id

  rule {
    id     = "expire"
    status = "Enabled"
    filter {}
    expiration {
      days = 14
    }
    abort_incomplete_multipart_upload {
      days_after_initiation = 1
    }
  }
}

resource "aws_iam_role" "honeycomb_firehose" {
  name = "seslogin-honeycomb-firehose-role"
  assume_role_policy = jsonencode({
    Version = "2012-10-17"
    Statement = [{
      Effect    = "Allow"
      Principal = { Service = "firehose.amazonaws.com" }
      Action    = "sts:AssumeRole"
      Condition = { StringEquals = { "aws:SourceAccount" = local.account_id } }
    }]
  })
}

resource "aws_iam_role_policy" "honeycomb_firehose_s3" {
  name = "write-failed-batches"
  role = aws_iam_role.honeycomb_firehose.id

  policy = jsonencode({
    Version = "2012-10-17"
    Statement = [
      {
        Effect   = "Allow"
        Action   = ["s3:GetBucketLocation", "s3:ListBucket", "s3:ListBucketMultipartUploads"]
        Resource = aws_s3_bucket.honeycomb_failed.arn
      },
      {
        Effect   = "Allow"
        Action   = ["s3:PutObject", "s3:GetObject", "s3:AbortMultipartUpload"]
        Resource = "${aws_s3_bucket.honeycomb_failed.arn}/*"
      },
    ]
  })
}

resource "aws_kinesis_firehose_delivery_stream" "honeycomb" {
  count = local.honeycomb_enabled ? 1 : 0

  name        = "seslogin-honeycomb"
  destination = "http_endpoint"

  http_endpoint_configuration {
    name       = "Honeycomb"
    url        = "https://api.honeycomb.io/1/kinesis_events/seslogin-api"
    access_key = var.honeycomb_api_key
    role_arn   = aws_iam_role.honeycomb_firehose.arn

    # Whichever comes first. The interval is how far behind Honeycomb runs.
    buffering_size     = 1
    buffering_interval = 60
    retry_duration     = 300
    s3_backup_mode     = "FailedDataOnly"

    request_configuration {
      content_encoding = "GZIP"
    }

    s3_configuration {
      role_arn           = aws_iam_role.honeycomb_firehose.arn
      bucket_arn         = aws_s3_bucket.honeycomb_failed.arn
      buffering_size     = 5
      buffering_interval = 300
      compression_format = "GZIP"
    }
  }

  depends_on = [aws_iam_role_policy.honeycomb_firehose_s3]
}

# CloudWatch Logs puts matching lines on the stream as this role.
resource "aws_iam_role" "honeycomb_logs" {
  name = "seslogin-honeycomb-logs-role"
  assume_role_policy = jsonencode({
    Version = "2012-10-17"
    Statement = [{
      Effect    = "Allow"
      Principal = { Service = "logs.amazonaws.com" }
      Action    = "sts:AssumeRole"
      Condition = {
        StringLike = { "aws:SourceArn" = "arn:aws:logs:${local.region}:${local.account_id}:*" }
      }
    }]
  })
}

resource "aws_iam_role_policy" "honeycomb_logs_firehose" {
  name = "put-records"
  role = aws_iam_role.honeycomb_logs.id

  policy = jsonencode({
    Version = "2012-10-17"
    Statement = [{
      Effect   = "Allow"
      Action   = ["firehose:PutRecord", "firehose:PutRecordBatch"]
      Resource = "arn:aws:firehose:${local.region}:${local.account_id}:deliverystream/seslogin-honeycomb"
    }]
  })
}

resource "aws_cloudwatch_log_subscription_filter" "honeycomb" {
  for_each = local.honeycomb_enabled ? toset(local.honeycomb_api_functions) : toset([])

  name            = "honeycomb-api-requests"
  log_group_name  = "/aws/lambda/${each.key}"
  filter_pattern  = "{ ($.log_type = \"api_request\") && ($.sampled IS TRUE) }"
  destination_arn = aws_kinesis_firehose_delivery_stream.honeycomb[0].arn
  role_arn        = aws_iam_role.honeycomb_logs.arn

  depends_on = [aws_iam_role_policy.honeycomb_logs_firehose]
}
