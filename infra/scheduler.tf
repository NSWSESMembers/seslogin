resource "aws_scheduler_schedule" "member_sync_hourly" {
  name       = "seslogin-member-sync-hourly"
  group_name = "default"
  state      = var.background_jobs_enabled ? "ENABLED" : "DISABLED"

  flexible_time_window {
    mode = "OFF"
  }

  # Run once per hour so the dispatcher can splay locations across 24 buckets.
  schedule_expression          = "cron(0 * * * ? *)"
  schedule_expression_timezone = "UTC"

  target {
    arn      = aws_lambda_function.dispatcher.arn
    role_arn = aws_iam_role.scheduler.arn
    input    = "{}"
  }
}

resource "aws_scheduler_schedule" "checker_daily" {
  name       = "seslogin-checker-daily"
  group_name = "default"
  state      = var.background_jobs_enabled ? "ENABLED" : "DISABLED"

  flexible_time_window {
    mode = "OFF"
  }

  # 6 AM Sydney time (handles AEST/AEDT automatically).
  # Runs a few hours after all locations should have completed their nightly sync.
  schedule_expression          = "cron(0 6 * * ? *)"
  schedule_expression_timezone = "Australia/Sydney"

  target {
    arn      = aws_lambda_function.checker.arn
    role_arn = aws_iam_role.scheduler.arn
    input    = "{}"
  }
}

resource "aws_scheduler_schedule" "open_period_notice_hourly" {
  name       = "seslogin-open-period-notice-hourly"
  group_name = "default"
  state      = var.background_jobs_enabled ? "ENABLED" : "DISABLED"

  flexible_time_window {
    mode = "OFF"
  }

  # Hourly at :30 from 07:30 to 20:30 Sydney time — 14 runs a day. The window is
  # daytime-only on purpose: this job emails members, and nobody should be woken
  # by a reminder that they forgot to sign out. The job re-checks the hour itself
  # so a manual invocation can't bypass it.
  schedule_expression          = "cron(30 7-20 * * ? *)"
  schedule_expression_timezone = "Australia/Sydney"

  target {
    arn      = aws_lambda_function.open_period_notice.arn
    role_arn = aws_iam_role.scheduler.arn
    input    = "{}"
  }
}

resource "aws_scheduler_schedule" "kiosk_offline" {
  name       = "seslogin-kiosk-offline"
  group_name = "default"
  state      = var.background_jobs_enabled ? "ENABLED" : "DISABLED"

  flexible_time_window {
    mode = "OFF"
  }

  # Every 5 minutes, at any hour: the shortest threshold is 15 minutes (preprod), so
  # an alert is at most 5 minutes late.
  schedule_expression = "rate(5 minutes)"

  target {
    arn      = aws_lambda_function.kiosk_offline.arn
    role_arn = aws_iam_role.scheduler.arn
    input    = "{}"
  }
}

resource "aws_scheduler_schedule" "activity_summary_nightly" {
  name       = "seslogin-activity-summary-nightly"
  group_name = "default"
  state      = var.background_jobs_enabled ? "ENABLED" : "DISABLED"

  flexible_time_window {
    mode = "OFF"
  }

  # 00:05 Sydney time — sends the previous day's activity summary emails.
  schedule_expression          = "cron(5 0 * * ? *)"
  schedule_expression_timezone = "Australia/Sydney"

  target {
    arn      = aws_lambda_function.activity_summary.arn
    role_arn = aws_iam_role.scheduler.arn
    input    = "{}"
  }
}

resource "aws_scheduler_schedule" "change_digest_daily" {
  name       = "seslogin-change-digest-daily"
  group_name = "default"
  state      = var.background_jobs_enabled ? "ENABLED" : "DISABLED"

  flexible_time_window {
    mode = "OFF"
  }

  # 06:30 Sydney time — emails the previous Sydney day's membership changes.
  schedule_expression          = "cron(30 6 * * ? *)"
  schedule_expression_timezone = "Australia/Sydney"

  target {
    arn      = aws_lambda_function.change_digest.arn
    role_arn = aws_iam_role.scheduler.arn
    input    = "{}"
  }
}

resource "aws_scheduler_schedule" "location_sync_nightly" {
  name       = "seslogin-location-sync-nightly"
  group_name = "default"
  state      = var.background_jobs_enabled ? "ENABLED" : "DISABLED"

  flexible_time_window {
    mode = "OFF"
  }

  # 2 AM UTC daily — off-peak, no DST complications.
  schedule_expression          = "cron(0 2 * * ? *)"
  schedule_expression_timezone = "UTC"

  target {
    arn      = aws_lambda_function.sync_locations.arn
    role_arn = aws_iam_role.scheduler.arn
    input    = "{}"
  }
}

resource "aws_scheduler_schedule" "directory_sync_nightly" {
  name       = "seslogin-directory-sync-nightly"
  group_name = "default"
  state      = var.background_jobs_enabled ? "ENABLED" : "DISABLED"

  flexible_time_window {
    mode = "OFF"
  }

  # 04:00 Sydney time: after the 02:00 UTC location sync (12:00/13:00 Sydney the
  # previous day), which maps locations to directory entities, and before the
  # 06:00 checker.
  schedule_expression          = "cron(0 4 * * ? *)"
  schedule_expression_timezone = "Australia/Sydney"

  target {
    arn      = aws_lambda_function.sync_directory.arn
    role_arn = aws_iam_role.scheduler.arn
    input    = "{}"
  }
}

resource "aws_scheduler_schedule" "badge_nightly" {
  name       = "seslogin-badge-nightly"
  group_name = "default"

  flexible_time_window {
    mode = "OFF"
  }

  # 01:15 Sydney time every day.
  schedule_expression          = "cron(15 1 * * ? *)"
  schedule_expression_timezone = "Australia/Sydney"

  target {
    arn      = aws_lambda_function.badge_nightly.arn
    role_arn = aws_iam_role.scheduler.arn
    input    = "{}"
  }
}

resource "aws_scheduler_schedule" "badge_digest_weekly" {
  name       = "seslogin-badge-digest-weekly"
  group_name = "default"

  flexible_time_window {
    mode = "OFF"
  }

  # 07:00 Sydney time every Monday — after badge_nightly's daily run, clear
  # of the midnight sync/summary jobs.
  schedule_expression          = "cron(0 7 ? * MON *)"
  schedule_expression_timezone = "Australia/Sydney"

  target {
    arn      = aws_lambda_function.badge_digest.arn
    role_arn = aws_iam_role.scheduler.arn
    input    = "{}"
  }
}

resource "aws_scheduler_schedule" "badge_congrats_daily" {
  name       = "seslogin-badge-congrats-daily"
  group_name = "default"

  flexible_time_window {
    mode = "OFF"
  }

  # 19:00 Sydney time every day: the end of the day. Wins after it, and anything
  # badge_nightly awards at 01:15, go out the following evening.
  schedule_expression          = "cron(0 19 * * ? *)"
  schedule_expression_timezone = "Australia/Sydney"

  target {
    arn      = aws_lambda_function.badge_congrats.arn
    role_arn = aws_iam_role.scheduler.arn
    input    = "{}"
  }
}
