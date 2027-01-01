---
title: Activity
summary: See who has signed in, fix entries, and record time members forgot to log.
order: 50
---

Each time a member signs in and out, SESLogin records an **activity entry**
(sometimes called a period): who, when, for how long, and the category they
chose. The **Activity** menu is where you check and correct them.

## Previous Periods

**Activity** opens on **Previous Periods**: every entry at your unit, newest
first, grouped by day with a count of entries and members.

- It includes visitors, members who don't belong to your unit. A visitor shows
  as "Visiting from" their unit under their name. A member of your unit whose
  primary unit is elsewhere shows as "Primary:" that unit, and is not a visitor.
- Filter by name or SES ID with the box at the top, or by category with
  **Categories**.
- Scroll down to load older entries.

![The activity list, with the filter, a day heading and an entry's Edit and Delete buttons highlighted](../screenshots/activity-list.png "Previous Periods: every entry, grouped by day.")

## Seeing which kiosk was used

Each entry remembers the kiosk the member signed in at and the one they signed
out at. Times that came from a kiosk have a dotted underline: hover over one, or
tap it on a touchscreen, to see the kiosk's name.

Entries added with **New Period** have no kiosk, and neither does a finish time
an admin set for someone who never signed out. Editing an entry keeps the kiosks
it already had.

## Who is signed in now

**Incomplete Periods** lists everyone who is signed in right now, with when they
arrived. Someone still on the list long after they've gone home probably forgot
to sign out — [fix their entry](#correcting-an-entry).

![Incomplete Periods, highlighting a member who signed in yesterday and the Edit button next to them](../screenshots/incomplete-periods.png "Bob signed in yesterday and never signed out.")

## Correcting an entry

Admins can correct any entry, including one that's still open.

1. Press **Edit** next to the entry.
2. Change the **Category**, **Start time** or **End time**. The buttons under each
   time (**-1d**, **-1h**, **+1h**, **+1d**, **Now**) nudge it, and **Copy start
   time** copies the start into the end so you only have to change the hour.
3. Add a **Comment** if it helps explain the change.
4. Press **Save**.

![The edit form, with the end time and its adjustment buttons, and Save, highlighted](../screenshots/activity-edit.png "Set the right finish time, then press Save.")

You'll be warned if the end time is before the start, or more than 24 hours
after it.

Every change is recorded in the [audit log](audit-log.md). If your unit exports to
NITC, the change is sent to the NITC too — see [NITC export](nitc.md).

## Asking a member to fix their own entry

Rather than guessing a member's finish time, an Admin can email them a link to
fix it themselves. Press **Remind** next to the entry and confirm. SESLogin
emails the member at the address SES holds for them, and tells you which address
it used.

The link opens just that one entry, needs no sign-in, and works for 48 hours.
The member enters when they finished and what they did, then saves. If the entry
is still open, the email asks whether they forgot to sign out; if it's finished,
it asks them to check it.

You can send one reminder per entry every 15 minutes. **Remind** isn't offered
for guests, and fails if SES has no email address for the member.

Every reminder also ends with a link to the member's own
[email settings](../kiosk/email-settings.md), where they can turn off reminders
for forgetting to sign out. If a member has turned them off, **Remind** on one
of their open entries fails and says so; reminders to check a finished entry
still go.

## Automatic sign-out reminders

> [!NOTE]
> This is in beta, so how it works may change.

SESLogin can send that email for you. With sign-out reminders turned on for your
unit, anyone still signed in there about 12 hours after they arrived is emailed a
link to enter their own finish time, including members visiting from other units.
See [what members receive](../kiosk/forgot-to-sign-out.md#getting-a-forgot-to-sign-out-email).

- If the entry is still open, they get a second email after about a day and a last
  one after about two days. Emails only go out during the day.
- Pressing **Remind** yourself holds the next automatic email off for 12 hours.
- Guests, members SES has no email address for, and members who turned reminders
  off aren't emailed. Their entries stay under **Incomplete Periods** for you to fix.
- Entries already open for more than a day and a half when it's turned on aren't
  emailed about.

It's a **unit setting**, off until it's turned on. Unit settings are managed by the
SESLogin maintainers, so ask them to turn it on or off: use **Help/Feedback?** at the
bottom of any admin page, or email
[support@seslogin.com](mailto:support@seslogin.com).

## Entries nobody signs out of

An entry still open 30 days after it started is closed for you, overnight. It gets
an end time one hour after the start, no category, and the comment **Closed
automatically: no sign-out after 30 days.** This happens at every unit, for members
and guests, and nobody is emailed. The hour counts towards the member's total, so
[correct the entry](#correcting-an-entry) if you know when they really left.

## Adding time by hand

If a member forgot to use the kiosk altogether, record their time with **New
Period**: choose the **Member** and **Category**, set the start and end times,
and press **Save**.

## Deleting an entry

Press **Delete** next to an entry that shouldn't exist — a duplicate, or a test
sign-in. You'll be asked to confirm.

## Guests

If a kiosk has the **Guests** option on (see
[kiosk settings](kiosks.md#options)), visitors without an SES membership can sign
in by name. Their entries appear in the activity list with the name they gave, and
their reason for visiting and who they're visiting, if they said, as the comment.
You can edit a guest's name and times, but guests have no category and aren't
counted in member reports.
