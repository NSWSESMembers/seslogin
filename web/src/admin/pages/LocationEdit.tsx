import { useState } from "react";
import { useNavigate, useParams } from "react-router";
import { graphql, useMutation } from "react-relay";
import { useRetryableLazyLoadQuery } from "../../components/useRetryableLazyLoadQuery";
import type { LocationEditQuery } from "./__generated__/LocationEditQuery.graphql";
import type { LocationEditMutation } from "./__generated__/LocationEditMutation.graphql";
import { BetaBadge } from "../components/BetaBadge";
import { useNotify } from "../components/useNotify";
import { FieldList, FormField } from "../../components/ui/FormField";
import TextInput from "../../components/ui/TextInput";
import { Button } from "../../components/ui/Button";
import { Muted } from "../../components/ui/Muted";

export default function EditLocation() {
  const params = useParams();
  const navigate = useNavigate();
  const { notifyError, notifySuccess } = useNotify();
  const id = params.locationId!;

  const data = useRetryableLazyLoadQuery<LocationEditQuery>(
    graphql`
      query LocationEditQuery($id: ID!) @throwOnFieldError {
        location(id: $id) {
          id
          name
          enabled
          nitcEnabled
          nitcCompleteOnExport
          gamificationEnabled
          badgeEmailsEnabled
          signOutRemindersEnabled
        }
      }
    `,
    { id },
  );

  const [commitMutation, isMutationInFlight] =
    useMutation<LocationEditMutation>(graphql`
      mutation LocationEditMutation(
        $id: ID!
        $name: String!
        $enabled: Boolean!
        $nitcEnabled: Int
        $nitcCompleteOnExport: Boolean
        $gamificationEnabled: Boolean
        $badgeEmailsEnabled: Boolean
        $signOutRemindersEnabled: Boolean
      ) {
        updateLocation(
          id: $id
          name: $name
          enabled: $enabled
          nitcEnabled: $nitcEnabled
          nitcCompleteOnExport: $nitcCompleteOnExport
          gamificationEnabled: $gamificationEnabled
          badgeEmailsEnabled: $badgeEmailsEnabled
          signOutRemindersEnabled: $signOutRemindersEnabled
        ) {
          id
          name
          enabled
          nitcEnabled
          nitcCompleteOnExport
          gamificationEnabled
          badgeEmailsEnabled
          signOutRemindersEnabled
        }
      }
    `);

  const location = data.location;
  // Congratulations emails only mean anything with gamification on, so the
  // checkbox follows the Gamification one.
  const [gamificationChecked, setGamificationChecked] = useState(
    location.gamificationEnabled,
  );

  async function handleSubmit(formData: FormData) {
    const name = formData.get("name")?.toString() || "";
    const enabled = formData.get("enabled") === "on";
    const nitcEnabledDate = formData.get("nitcEnabled")?.toString() || "";
    const nitcEnabled = nitcEnabledDate
      ? Math.floor(new Date(nitcEnabledDate + "T00:00:00Z").getTime() / 1000)
      : null;
    const nitcCompleteOnExport = formData.get("nitcCompleteOnExport") === "on";
    const gamificationEnabled = formData.get("gamificationEnabled") === "on";
    // Hidden while gamification is off: leave the stored setting as it is.
    const badgeEmailsEnabled = gamificationEnabled
      ? formData.get("badgeEmailsEnabled") === "on"
      : null;
    const signOutRemindersEnabled =
      formData.get("signOutRemindersEnabled") === "on";

    try {
      await new Promise((resolve, reject) => {
        commitMutation({
          variables: {
            id: location.id,
            name,
            enabled,
            nitcEnabled,
            nitcCompleteOnExport,
            gamificationEnabled,
            badgeEmailsEnabled,
            signOutRemindersEnabled,
          },
          onCompleted: resolve,
          onError: reject,
          updater: (store) => {
            store.invalidateStore();
          },
        });
      });
    } catch (err) {
      notifyError(err, "Couldn't save location");
      return;
    }

    notifySuccess("Location saved");
    navigate("/admin/locations");
  }

  return (
    <>
      <p className="my-4">Edit the location's details, then click Save.</p>

      <form action={handleSubmit}>
        <FieldList>
          <FormField label={<label htmlFor="name">Name</label>}>
            <TextInput
              type="text"
              name="name"
              id="name"
              defaultValue={location.name}
              required
            />
          </FormField>
          <FormField label={<label htmlFor="enabled">Enabled</label>}>
            <input
              type="checkbox"
              name="enabled"
              id="enabled"
              defaultChecked={location.enabled}
            />
          </FormField>
          <FormField
            label={<label htmlFor="nitcEnabled">NITC Export From</label>}
          >
            <TextInput
              type="date"
              name="nitcEnabled"
              id="nitcEnabled"
              width="medium"
              defaultValue={
                location.nitcEnabled
                  ? new Date(location.nitcEnabled * 1000)
                      .toISOString()
                      .slice(0, 10)
                  : ""
              }
            />
          </FormField>
          <FormField
            label={
              <label htmlFor="nitcCompleteOnExport">
                Mark NITCs as completed
              </label>
            }
          >
            <input
              type="checkbox"
              name="nitcCompleteOnExport"
              id="nitcCompleteOnExport"
              defaultChecked={location.nitcCompleteOnExport}
            />
            <div className="text-xs text-ink-muted">
              Untick to leave exported NITCs incomplete in SES so they can be
              reviewed and finalised there.
            </div>
          </FormField>
          <FormField
            label={<label htmlFor="gamificationEnabled">Gamification</label>}
          >
            <input
              type="checkbox"
              name="gamificationEnabled"
              id="gamificationEnabled"
              checked={gamificationChecked}
              onChange={(e) => setGamificationChecked(e.target.checked)}
            />
            <Muted className="mt-1.5 text-xs">
              Tick to let this location's members earn badges for their
              attendance.
            </Muted>
          </FormField>
          {gamificationChecked && (
            <FormField
              label={
                <label htmlFor="badgeEmailsEnabled">
                  Congratulations emails
                </label>
              }
            >
              <input
                type="checkbox"
                name="badgeEmailsEnabled"
                id="badgeEmailsEnabled"
                defaultChecked={location.badgeEmailsEnabled}
              />
              <Muted className="mt-1.5 text-xs">
                Tick to email members each evening about the badges they earned
                and the trophies they took.
              </Muted>
            </FormField>
          )}
          <FormField
            label={
              <span className="inline-flex items-center gap-2">
                <label htmlFor="signOutRemindersEnabled">
                  Sign-out reminders
                </label>
                <BetaBadge />
              </span>
            }
          >
            <input
              type="checkbox"
              name="signOutRemindersEnabled"
              id="signOutRemindersEnabled"
              defaultChecked={location.signOutRemindersEnabled}
            />
            <Muted className="mt-1.5 text-xs">
              Tick to email people still signed in here after 12 hours a link to
              enter their finish time. They get up to three emails, at about 12,
              24 and 48 hours, during the day only.
            </Muted>
          </FormField>
          <FormField>
            <Button type="submit" disabled={isMutationInFlight}>
              Save
            </Button>
          </FormField>
        </FieldList>
      </form>
    </>
  );
}
