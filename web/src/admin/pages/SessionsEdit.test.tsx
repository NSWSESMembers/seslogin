import "@testing-library/jest-dom/vitest";
import { describe, it, expect, vi } from "vitest";
import { Suspense, act } from "react";
import UserEvent from "@testing-library/user-event";
import { render } from "@testing-library/react";
import { MemoryRouter, Routes, Route } from "react-router";
import { RelayEnvironmentProvider } from "react-relay";
import { MockPayloadGenerator, createMockEnvironment } from "relay-test-utils";
import SessionsEdit from "./SessionsEdit";
vi.mock("../components/useCanEditSelectedLocation", () => ({
  default: () => true,
}));

import {
  NotifyContext,
  type NotifyContextValue,
} from "../components/useNotify";

// relay-test-utils reaches for jest.fn() internally; shim it for vitest.
(globalThis as unknown as { jest: { fn: typeof vi.fn } }).jest = { fn: vi.fn };

const notify: NotifyContextValue = {
  notify: vi.fn(),
  notifySuccess: vi.fn(),
  notifyError: vi.fn(),
  dismiss: vi.fn(),
};

function renderAt(environment: ReturnType<typeof createMockEnvironment>) {
  return render(
    <RelayEnvironmentProvider environment={environment}>
      <NotifyContext.Provider value={notify}>
        <MemoryRouter initialEntries={["/admin/sessions/session1"]}>
          <Suspense fallback={<p>Loading</p>}>
            <Routes>
              <Route path="/admin/sessions" element={<p>Kiosk list</p>} />
              <Route
                path="/admin/sessions/:sessionId"
                element={<SessionsEdit />}
              />
            </Routes>
          </Suspense>
        </MemoryRouter>
      </NotifyContext.Provider>
    </RelayEnvironmentProvider>,
  );
}

const offlineAlert = {
  enabled: false,
  afterSeconds: null,
  effectiveAfterSeconds: 1800,
  thresholdOptions: [1800, 3600, 14400, 86400],
  recipients: [],
};

describe("SessionsEdit", () => {
  it("shows the mutation's own result on the next visit, not the pre-edit record", async () => {
    const environment = createMockEnvironment();
    const first = renderAt(environment);

    // Every mock pins the same `id`: generated ids depend on the shape of each
    // operation, so the query and the mutation would otherwise only agree on the
    // kiosk's id by coincidence.
    act(() => {
      environment.mock.resolveMostRecentOperation((op) =>
        MockPayloadGenerator.generate(op, {
          Session: () => ({
            id: "session1",
            name: "Old Name",
            config: {},
            healthcheckUrl: null,
            clientInfo: null,
          }),
          SessionOfflineAlert: () => offlineAlert,
        }),
      );
    });

    const nameInput = await first.findByLabelText("Name");
    expect(nameInput).toHaveValue("Old Name");

    const user = UserEvent.setup();
    await user.clear(nameInput);
    await user.type(nameInput, "New Name");
    await user.click(first.getByRole("button", { name: "Save" }));

    // The mutation response is the only thing telling the client what the server now
    // has. If updateSession's selection ever regresses to just `__typename` (its
    // original, buggy shape — see issue #239), this resolves with no `updateSession`
    // fields to normalize, the kiosk record in the store keeps its pre-edit values,
    // and the assertions below catch it instead of silently passing.
    act(() => {
      environment.mock.resolveMostRecentOperation((op) =>
        MockPayloadGenerator.generate(op, {
          Session: () => ({
            id: "session1",
            name: "New Name",
            config: {},
            healthcheckUrl: null,
          }),
        }),
      );
    });

    await first.findByText("Kiosk list");
    expect(notify.notifySuccess).toHaveBeenCalledWith("Kiosk saved");

    // Leaving the page unmounts SessionsEdit, exactly like the real route swap to
    // the kiosk list. Then re-enter the same kiosk's edit form — the repro from
    // issue #239 — as a genuinely fresh mount rather than a second render of the
    // same instance.
    first.unmount();
    const second = renderAt(environment);

    // `useLazyLoadQuery`'s QueryResource keeps its own response cache for this exact
    // (query, variables) pair independent of the store's invalidation epoch (see
    // RelayErrorBoundary's doc comment for the same gotcha in the retry path), so this
    // fresh mount is not guaranteed to hit the network at all — it may render straight
    // from whatever the store already has. That's fine as long as the store already
    // has the right thing; it must never depend on a second round-trip to correct
    // itself.
    const pending = environment.mock.getAllOperations();
    act(() => {
      for (const op of pending) {
        environment.mock.resolve(
          op,
          MockPayloadGenerator.generate(op, {
            Session: () => ({
              id: "session1",
              name: "New Name",
              config: {},
              healthcheckUrl: null,
              clientInfo: null,
            }),
            SessionOfflineAlert: () => offlineAlert,
          }),
        );
      }
    });

    const nameInputAgain = await second.findByLabelText("Name");
    expect(nameInputAgain).toHaveValue("New Name");
  });

  it("saves offline alerts on their own, with the people ticked", async () => {
    const environment = createMockEnvironment();
    const page = renderAt(environment);
    act(() => {
      environment.mock.resolveMostRecentOperation((op) =>
        MockPayloadGenerator.generate(op, {
          Session: () => ({
            id: "session1",
            name: "Front desk",
            config: {},
            healthcheckUrl: null,
            clientInfo: null,
          }),
          SessionOfflineAlert: () => ({
            ...offlineAlert,
            // Saved on preprod, now on prod: shown as what applies.
            afterSeconds: 900,
            recipients: [
              { userId: "gone", email: "gone@example.com", qualifies: false },
            ],
          }),
          Location: () => ({
            gamificationEnabled: false,
            usersWithAccess: [
              { id: "u1", email: "admin@example.com", role: "ADMIN" },
              { id: "u2", email: "viewer@example.com", role: "READ_ONLY" },
            ],
          }),
        }),
      );
    });

    const user = UserEvent.setup();
    await user.click(
      await page.findByLabelText("Email people when this kiosk goes offline"),
    );
    expect(page.getByLabelText("Offline for")).toHaveValue("1800");
    expect(
      page.getByText(/set to 15 minutes, which it can't use now/),
    ).toBeInTheDocument();
    expect(
      page.getByText(/No longer has access to this unit/),
    ).toBeInTheDocument();
    await user.click(
      page.getByRole("checkbox", { name: /viewer@example.com/ }),
    );
    await user.click(page.getByRole("checkbox", { name: /gone@example.com/ }));
    await user.selectOptions(page.getByLabelText("Offline for"), "3600");
    await user.click(page.getByRole("button", { name: "Save offline alerts" }));

    const op = environment.mock.getMostRecentOperation();
    expect(op.request.node.operation.name).toBe(
      "SessionOfflineAlertFormMutation",
    );
    expect(op.request.variables).toEqual({
      id: "session1",
      enabled: true,
      afterSeconds: 3600,
      userIds: ["u2"],
    });
    act(() => {
      environment.mock.resolve(
        op,
        MockPayloadGenerator.generate(op, {
          SessionOfflineAlert: () => offlineAlert,
        }),
      );
    });
    await vi.waitFor(() =>
      expect(notify.notifySuccess).toHaveBeenCalledWith("Offline alerts saved"),
    );
  });
});
