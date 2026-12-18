import { useState } from "react";
import { graphql, useFragment, useMutation } from "react-relay";
import { FieldList, FormField } from "../../components/ui/FormField";
import { OptionList, OptionRow } from "../../components/ui/OptionList";
import Select from "../../components/ui/Select";
import { Button } from "../../components/ui/Button";
import { Muted } from "../../components/ui/Muted";
import { useNotify } from "./useNotify";
import type { SessionOfflineAlertForm_session$key } from "./__generated__/SessionOfflineAlertForm_session.graphql";
import type { SessionOfflineAlertFormMutation } from "./__generated__/SessionOfflineAlertFormMutation.graphql";

/** "15 minutes", "1 hour", "24 hours": the server's own wording for a threshold. */
function describeSeconds(seconds: number): string {
  const [n, unit] =
    seconds % 3600 === 0
      ? [seconds / 3600, "hour"]
      : [Math.ceil(seconds / 60), "minute"];
  return n === 1 ? `1 ${unit}` : `${n} ${unit}s`;
}

const ROLE_LABEL = { ADMIN: "Admin", READ_ONLY: "Read only" } as const;

/**
 * Who is emailed when this kiosk goes offline, and after how long. Its own form and
 * Save, apart from the kiosk's settings: these never reach the kiosk.
 */
export default function SessionOfflineAlertForm({
  session: sessionKey,
}: {
  session: SessionOfflineAlertForm_session$key;
}) {
  const session = useFragment(
    graphql`
      fragment SessionOfflineAlertForm_session on Session {
        id
        offlineAlert {
          enabled
          afterSeconds
          effectiveAfterSeconds
          thresholdOptions
          recipients {
            userId
            email
            qualifies
          }
        }
        location {
          usersWithAccess {
            id
            email
            role
          }
        }
      }
    `,
    sessionKey,
  );
  const { notifyError, notifySuccess } = useNotify();
  const [commit, isInFlight] = useMutation<SessionOfflineAlertFormMutation>(
    graphql`
      mutation SessionOfflineAlertFormMutation(
        $id: ID!
        $enabled: Boolean!
        $afterSeconds: Int
        $userIds: [ID!]!
      ) {
        updateSessionOfflineAlert(
          id: $id
          enabled: $enabled
          afterSeconds: $afterSeconds
          userIds: $userIds
        ) {
          ...SessionOfflineAlertForm_session
        }
      }
    `,
  );

  const alert = session.offlineAlert;
  const options = alert?.thresholdOptions ?? [];
  const savedAfter = alert?.afterSeconds ?? null;
  const [enabled, setEnabled] = useState(alert?.enabled ?? false);
  const [afterSeconds, setAfterSeconds] = useState<number>(
    savedAfter !== null && options.includes(savedAfter)
      ? savedAfter
      : (alert?.effectiveAfterSeconds ?? options[0] ?? 1800),
  );
  const [userIds, setUserIds] = useState<ReadonlySet<string>>(
    () => new Set(alert?.recipients.map((r) => r.userId) ?? []),
  );

  if (!alert) {
    return null;
  }

  const candidates = session.location.usersWithAccess;
  const candidateIds = new Set(candidates.map((u) => u.id));
  // Chosen before but no longer able to be: shown so they can be removed.
  const lapsed = alert.recipients.filter(
    (r) => !r.qualifies || !candidateIds.has(r.userId),
  );

  function toggle(id: string, on: boolean) {
    setUserIds((current) => {
      const next = new Set(current);
      if (on) {
        next.add(id);
      } else {
        next.delete(id);
      }
      return next;
    });
  }

  async function handleSubmit(event: React.FormEvent) {
    event.preventDefault();
    try {
      await new Promise((resolve, reject) => {
        commit({
          variables: {
            id: session.id,
            enabled,
            afterSeconds,
            userIds: [...userIds],
          },
          onCompleted: (_, errors) =>
            errors?.length ? reject(new Error(errors[0].message)) : resolve(_),
          onError: reject,
        });
      });
    } catch (err) {
      notifyError(err, "Couldn't save offline alerts");
      return;
    }
    notifySuccess("Offline alerts saved");
  }

  return (
    <form onSubmit={handleSubmit} aria-label="Offline alerts">
      <FieldList>
        <FormField label="Offline alerts">
          <label className="flex items-start gap-2">
            <input
              type="checkbox"
              name="offlineAlertEnabled"
              checked={enabled}
              onChange={(e) => setEnabled(e.target.checked)}
              className="mt-1"
            />
            <span>Email people when this kiosk goes offline</span>
          </label>
          <Muted className="mt-1.5">
            Each person gets one email when the kiosk stops checking in, and one
            more when it is back. Leave this off for a kiosk that is switched
            off between uses.
          </Muted>
        </FormField>
        <FormField
          label={<label htmlFor="offlineAlertAfter">Offline for</label>}
        >
          <Select
            id="offlineAlertAfter"
            name="offlineAlertAfter"
            width="auto"
            value={afterSeconds}
            onChange={(e) => setAfterSeconds(Number(e.target.value))}
          >
            {options.map((seconds) => (
              <option key={seconds} value={seconds}>
                {describeSeconds(seconds)}
              </option>
            ))}
          </Select>
          <Muted className="mt-1.5">
            How long after the kiosk last checked in before people are emailed.
            15 minutes is only offered for a kiosk running the preprod version.
            {savedAfter !== null && !options.includes(savedAfter) && (
              <>
                {" "}
                This kiosk was set to {describeSeconds(savedAfter)}, which it
                can't use now, so it is treated as{" "}
                {describeSeconds(alert.effectiveAfterSeconds)}.
              </>
            )}
          </Muted>
        </FormField>
        <FormField label="Who to email">
          {candidates.length === 0 && lapsed.length === 0 ? (
            <Muted>Nobody has access to this unit yet.</Muted>
          ) : (
            <OptionList role="group" aria-label="Who to email">
              {candidates.map((user) => (
                <OptionRow
                  key={user.id}
                  input={
                    <input
                      type="checkbox"
                      name="offlineAlertUserIds"
                      value={user.id}
                      checked={userIds.has(user.id)}
                      onChange={(e) => toggle(user.id, e.target.checked)}
                      className="mt-0.5"
                    />
                  }
                  title={user.email}
                  description={
                    user.role === "ADMIN" || user.role === "READ_ONLY"
                      ? ROLE_LABEL[user.role]
                      : ""
                  }
                />
              ))}
              {lapsed.map((recipient) => (
                <OptionRow
                  key={recipient.userId}
                  input={
                    <input
                      type="checkbox"
                      name="offlineAlertUserIds"
                      value={recipient.userId}
                      checked={userIds.has(recipient.userId)}
                      onChange={(e) =>
                        toggle(recipient.userId, e.target.checked)
                      }
                      className="mt-0.5"
                    />
                  }
                  title={recipient.email ?? "A deleted user"}
                  description="No longer has access to this unit, so won't be emailed. Untick to remove."
                />
              ))}
            </OptionList>
          )}
          <Muted className="mt-1.5">
            Anyone with Admin or Read only access to this unit can be chosen.
          </Muted>
        </FormField>
        <FormField>
          <Button type="submit" disabled={isInFlight}>
            Save offline alerts
          </Button>
        </FormField>
      </FieldList>
    </form>
  );
}
