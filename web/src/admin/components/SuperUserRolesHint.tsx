import { Muted } from "../../components/ui/Muted";

/** Why a super user, who has access everywhere, would hold a role at a unit too. */
export default function SuperUserRolesHint() {
  return (
    <Muted className="mb-2 text-sm">
      A super user can already view and change every unit. Give them a role at
      their own unit so they can be chosen for its kiosk offline alerts.
    </Muted>
  );
}
