import "@testing-library/jest-dom/vitest";
import { describe, it, expect, vi, beforeEach } from "vitest";
import { Suspense, act } from "react";
import UserEvent from "@testing-library/user-event";
import { render } from "@testing-library/react";
import { MemoryRouter, Route, Routes } from "react-router";
import { RelayEnvironmentProvider } from "react-relay";
import { MockPayloadGenerator, createMockEnvironment } from "relay-test-utils";
import UserEdit from "./UserEdit";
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

beforeEach(() => {
  vi.clearAllMocks();
});

const HINT = /A super user can already view and change every unit/;

async function renderPage(isSuper: boolean) {
  const environment = createMockEnvironment();
  const screen = render(
    <MemoryRouter initialEntries={["/admin/users/u1"]}>
      <RelayEnvironmentProvider environment={environment}>
        <NotifyContext.Provider value={notify}>
          <Suspense fallback={<p>Loading</p>}>
            <Routes>
              <Route path="/admin/users/:userId" element={<UserEdit />} />
              <Route path="/admin/users" element={<p>User list</p>} />
            </Routes>
          </Suspense>
        </NotifyContext.Provider>
      </RelayEnvironmentProvider>
    </MemoryRouter>,
  );
  act(() => {
    environment.mock.resolveMostRecentOperation((op) =>
      MockPayloadGenerator.generate(op, {
        Query: () => ({
          user: {
            id: "u1",
            email: "u1@example.com",
            isSuper,
            isDev: false,
            enabled: true,
            locationGrantIds: ["loc-a"],
            readOnlyLocationGrantIds: ["loc-b"],
            oauthGrants: [],
          },
          locations: [
            { id: "loc-a", name: "Unit A" },
            { id: "loc-b", name: "Unit B" },
            { id: "loc-c", name: "Unit C" },
          ],
        }),
      }),
    );
  });
  await screen.findByLabelText("Email");
  return { environment, screen, user: UserEvent.setup() };
}

describe("UserEdit", () => {
  it("lets a super user hold roles at units, and keeps them on save", async () => {
    const { environment, screen, user } = await renderPage(true);
    expect(screen.getByText(HINT)).toBeInTheDocument();
    expect(screen.getByLabelText("Role at Unit A")).toHaveValue("admin");
    expect(screen.getByLabelText("Role at Unit B")).toHaveValue("readOnly");

    await user.click(screen.getByLabelText("Add location"));
    await user.click(await screen.findByText("Unit C"));
    await user.click(screen.getByRole("button", { name: "Save" }));

    await vi.waitFor(() =>
      expect(environment.mock.getAllOperations()).toHaveLength(1),
    );
    expect(
      environment.mock.getMostRecentOperation().request.variables,
    ).toMatchObject({
      isSuper: true,
      locationGrants: ["loc-a", "loc-c"],
      readOnlyLocationGrants: ["loc-b"],
    });
  });

  it("keeps roles when someone is made a super user", async () => {
    const { environment, screen, user } = await renderPage(false);
    expect(screen.queryByText(HINT)).not.toBeInTheDocument();

    await user.click(screen.getByLabelText("Super"));
    expect(screen.getByText(HINT)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Save" }));

    await vi.waitFor(() =>
      expect(environment.mock.getAllOperations()).toHaveLength(1),
    );
    expect(
      environment.mock.getMostRecentOperation().request.variables,
    ).toMatchObject({
      isSuper: true,
      locationGrants: ["loc-a"],
      readOnlyLocationGrants: ["loc-b"],
    });
  });
});
