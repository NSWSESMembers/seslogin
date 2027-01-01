---
title: Setting up kiosks
summary: Turn a computer or tablet into a sign-in kiosk, choose its settings, and keep it running.
order: 30
video: 02-setting-up-a-kiosk
---

A **kiosk** is a computer or tablet at your unit where members sign in and out.
You can have as many as you like: members can sign in at one and out at another.

Setting one up takes about a minute and needs your phone (or any device you can
sign in to the admin dashboard on).

## What you need

- A computer or tablet with an up-to-date browser such as Chrome, Edge or
  Safari.
- A touchscreen, or a mouse and keyboard. A number-pad-only keyboard works well.
- A reasonably steady internet connection. Kiosks cope with brief drop-outs, but
  a flaky connection slows sign-ins down.
- Ideally, a computer that stays on, doesn't lock itself when idle, and opens the
  SESLogin kiosk page by itself after a power cut. See
  [Keeping a kiosk running](#keeping-a-kiosk-running).

## Setting up a kiosk

1. On the kiosk computer, open SESLogin and choose **Kiosk**. It shows a QR
   code.

   ![The kiosk setup screen with its QR code highlighted](../screenshots/kiosk-qr.png "The kiosk waiting to be set up.")

2. Scan the QR code with your phone's camera. It opens **Set up this computer**
   — sign in if you're asked to. The page says what the computer is now: for a
   computer that's new to SESLogin, "This computer isn't a kiosk at any of your
   units".
3. Leave **New kiosk** chosen. Choose your unit under **Location**, and give the
   kiosk a **Name** that says where it is, such as "Front desk" or "Training
   room".

   ![The setup page on a phone, with the Location and Name fields highlighted](../screenshots/kiosk-enrol.png "On your phone: choose the unit and name the kiosk.")

4. Check the [settings](#kiosk-settings) — the defaults suit most units.
5. Press **Save**.

Within a few seconds the kiosk switches over by itself and shows
"Please enter or scan your SES ID". It's ready to use.

![The kiosk ready for use, with the SES ID box highlighted](../screenshots/kiosk-ready.png "A kiosk ready for members to sign in.")

> [!TIP]
> Bookmark the kiosk page in the kiosk's browser, or set it as the home page,
> so it's easy to get back to.

## Kiosk settings

You choose these when you set a kiosk up, and can change them later with
**Edit** on the **Kiosks** page. The defaults suit most units.

![The kiosk settings on a phone, with the Mode and Options sections highlighted](../screenshots/kiosk-settings.png "Mode and Options are the settings most units change.")

### Mode

- **Scan** (usual): members sign in and out on this computer.
- **Status**: the screen becomes a live list of who is signed in at the unit,
  and how long for. Nobody can sign in on it — useful on a wall screen.

### Options

- **Guests**: adds a **Guest** button so visitors without an SES membership
  can sign in and out by name. Guests appear in your activity, but not in
  member reports.
- **Quick pick categories**: when a member signs out, shows buttons for the
  categories your unit and that member have used recently, before the full list.
  It saves time, and keeps everyone choosing the same categories.
- **Category search**: adds a **Search categories** box to the screens where
  members choose a category: the full category list, and the Quick pick if you
  have that turned on too (the two options work independently). Members type a
  few letters to find a category instead of tapping into each group. Each result
  shows its group, such as Training > Storm & Water: Ground. Training and
  Workshop - Participant come first and Workshop - Trainer, Trainer and Assessor
  last, so people who are unsure aren't steered into the instructor groups. On a
  touch kiosk, tapping the box brings up the keyboard.
- **Badges** (beta): counts sign-ins and sign-outs at this kiosk towards
  members' badges, and shows a member any badge they've just earned, and any of the
  unit's trophies they've taken or lost since their last scan. Only offered
  when your unit has badges turned on, which SESLogin's administrators do for
  you; it counts only for members who belong to a unit that has them on too. If your
  unit doesn't have badges turned on, members visiting from a unit that does still
  collect their Passport Stamps and distance badges when they sign in at your
  kiosks, which don't show them. The kiosk guide lists [every badge and how to earn it](../kiosk/badges.md).

### Other settings

- **Theme**: Auto follows the device's light or dark setting; Light and Dark
  fix it.
- **Interface**: Auto works for most kiosks. Choose **Touch** to show an
  on-screen number pad, or **Mouse & keyboard** to never show one, if the
  automatic choice gets it wrong.
- **Who's here**: shows the list of who's signed in on the kiosk's own screen —
  behind a **Button**, or **Always visible** beside the sign-in box.
  **Visible + Sign out** also puts a **Sign out** button next to each
  member, so the last person to leave can sign out anyone who forgot. It runs the
  usual sign-out steps, so someone still picks the category and checks the times.
- **Date and time**: shows a clock at the top right of the kiosk. It's **Off** unless
  you turn it on. **Default** looks like "Monday 28 December 2026 14:05 AEDT".
  **Custom** lets you choose what it shows: `ddd D MMM h:mm a` gives "Mon 28 Dec
  2:05 pm". The setting lists the codes you can use and shows how your format looks.
  The clock uses the computer's own time and time zone.
- **Message size**: **Large** makes the messages shown after someone signs in or
  out, or when something goes wrong, easier to read on a big screen. It may be too
  big for a tablet. It's **Normal** unless you change it.
- **Config Editor**: **Basic** shows the settings above. **Advanced** edits the
  same settings as raw text; you shouldn't need it.

## How members use a kiosk

1. A member types or scans their SES ID and presses enter (or the arrow). They're
   signed in.
2. When they leave, they enter their SES ID again. They pick a **category** for
   what they were doing, can adjust their start and finish times if needed, and
   are signed out.

If someone has been signed in for more than 12 hours, the kiosk asks whether they
forgot to sign out. Choosing **Yeah** back-dates the sign-out to one hour after
they arrived, and they can then correct the times before signing back in.

Members from other units can sign in at your kiosks. Their time appears in your
unit's activity, with their unit shown under their name ("Visiting from" for a
visitor, who doesn't belong to your unit). Before signing a visitor in, the
kiosk shows their name and primary unit and asks "Are you …?". Most mistyped SES
IDs belong to someone at another unit, so this stops people signing in as the
wrong person. Members of your own unit, including those whose primary unit is
another one but who also volunteer at yours, are signed in straight away.

The [kiosk guide](../kiosk/quick-start.md) explains all this for members. Point
your unit at it: it's at **/guide/kiosk** on the SESLogin site, and the home
page's **Guide** button leads there.

## The Kiosks page

**Kiosks** in the menu lists every kiosk at your unit:

- the coloured light shows its health — **OK**, **Warning**, **Problem**, or
  grey for **Expired/Unused**;
- **Last contact** is how long ago the kiosk last checked in;
- **Edit** renames a kiosk or changes its [settings](#kiosk-settings);
- **Delete** removes it, and the computer stops working as a kiosk.

![The Kiosks page, with a kiosk's health light, last contact and Edit and Delete buttons highlighted](../screenshots/kiosks-list.png "A healthy kiosk that checked in moments ago.")

Only Admins can add, change or delete kiosks.

### Offline alerts

SESLogin can email people when a kiosk stops checking in, for example because it
was switched off, lost its network connection or crashed. Each person gets one
email when the kiosk goes offline, with when it was last seen and a link to it,
and one more when it is back.

To set them up, press **Edit** on the kiosk, then under **Offline alerts**:

1. Tick **Email people when this kiosk goes offline**. Leave it off for a kiosk
   that is switched off between uses, or you'll be emailed every time.
2. Choose how long it must be **Offline for** before anyone is emailed: 30
   minutes, 1 hour, 4 hours or 24 hours. A kiosk running the preprod version of
   SESLogin can also use 15 minutes.
3. Under **Who to email**, tick the people. Anyone with Admin or Read only
   access to your unit can be chosen.
4. Press **Save offline alerts**. These save separately from the kiosk's other
   settings.

A healthy kiosk checks in every 15 minutes or so, which is why the shortest
choice is 30 minutes. Emails go out at any time of day or night.

If someone you chose later loses access to your unit, or their account is
disabled, they stop getting emails. The kiosk's page shows them as "No longer has
access to this unit" until you untick them and save.

Only Admins can see and change who is emailed.

### When a kiosk expires

A kiosk that hasn't been in touch for **two weeks** expires — usually because
the computer was switched off or the browser closed. It's marked **Expired** on
the **Kiosks** page. To bring it back, switch the kiosk on, wait for it to show
its QR code, and scan the code with your phone. **Set up this computer** says
"This computer is the kiosk …" with that kiosk already chosen under **An existing
kiosk**. Press **Bring kiosk back**, and the kiosk carries on within a few
seconds with its name and settings.

You have **two more weeks** to bring it back. After that the kiosk is retired: it
disappears from the **Kiosks** page (the [audit log](audit-log.md) records it),
and the computer has to be [set up again](#setting-up-a-kiosk).

### When a working kiosk shows its QR code again

If you scan a kiosk's QR code and **Set up this computer** says "This computer
isn't a kiosk at any of your units", the computer has lost what tied it to the
kiosk. This happens when the browser's data is cleared (by a browser or system
update, a privacy setting, or a different browser profile), or when the browser
opens a different address for SESLogin.

Choose **An existing kiosk**, then the unit and the kiosk this computer was. Each
kiosk says where it stands: **online on another computer**, **offline since** a
date, or **no computer**. Press **Use this computer** and confirm. The kiosk keeps
its name and settings, and switches over by itself within a few seconds. If
another computer is still using that kiosk, it's disconnected and shows its QR
code, so check you've picked the right one. If the kiosk or the computer was
changed while you were choosing (someone else set it up first, for example),
SESLogin says so and shows them as they are now so you can check before trying
again.

To stop it happening again, see [Keeping a kiosk running](#keeping-a-kiosk-running).

### If the kiosk says its clock is wrong

Every kiosk checks in using the computer's clock, so a computer whose date or time
is more than five minutes out can't sign anyone in or out. This can happen just
after a restart, before the computer has set its time. The kiosk then shows **This
computer's clock is wrong**, with the computer's time and the correct time.

The kiosk is still set up, so don't scan its QR code or set it up again. Open the
computer's date and time settings and turn on **Set time automatically** (on
Windows, also press **Sync now**), or set the correct time by hand. The kiosk
carries on by itself within a minute.

If the clock is wrong again after every restart, the computer's clock battery may
need replacing.

### Replaced kiosks

A kiosk marked **Replaced** belongs to a computer that has since been set up
again — possibly at another unit — so it's now a different entry. The old entry
stops working and stays only so you can see what happened. Delete it once you
don't need it, or leave it: it's removed automatically after two weeks.

## Keeping a kiosk running

- Set the computer not to sleep, lock or log out when idle, and to switch back on
  after a power cut.
- Set the computer to set its time automatically. A kiosk whose clock is more
  than five minutes out can't sign anyone in or out (see
  [If the kiosk says its clock is wrong](#if-the-kiosk-says-its-clock-is-wrong)).
- Make the browser open the SESLogin kiosk page when the computer starts, at
  exactly the address the kiosk was set up on. The kiosk is tied to that address
  in that browser, so another address or browser shows a QR code again.
- Don't let the browser clear its data when it closes, and don't use a private
  (InPrivate or Incognito) or guest window. Clearing it unties the kiosk.
- On Windows, Chrome has a kiosk mode that runs full-screen with no browser
  controls — [this guide](https://superuser.com/a/1363172) explains how.
- On a Raspberry Pi, [FullPageOS](https://github.com/guysoft/FullPageOS/) boots
  straight into a full-screen browser.
