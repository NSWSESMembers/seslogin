import "@testing-library/jest-dom/vitest";
import { describe, it, expect, vi } from "vitest";
import UserEvent from "@testing-library/user-event";
import { cleanup, render, screen, within } from "@testing-library/react";
import SessionForm from "./SessionForm";

// The config is only in React state until the form is submitted, so the way to
// see what an admin would save is to submit and read what the form posts.
async function pressWhosHereAndSave(
  initialConfig: Record<string, unknown>,
  label: string,
) {
  cleanup(); // a test may call this more than once
  const onSubmit = vi.fn();
  render(
    <SessionForm
      initialName="Kiosk"
      initialConfig={JSON.stringify(initialConfig)}
      isMutationInFlight={false}
      onSubmit={onSubmit}
    />,
  );
  const user = UserEvent.setup();
  const group = screen.getByRole("group", { name: "Who's here" });
  await user.click(within(group).getByRole("button", { name: label }));
  await user.click(screen.getByRole("button", { name: "Save" }));
  const formData = onSubmit.mock.calls[0][0] as FormData;
  return JSON.parse(formData.get("config") as string);
}

describe("SessionForm Who's here", () => {
  it("offers a sign out choice that sets both always-visible keys", async () => {
    const config = await pressWhosHereAndSave({}, "Visible + Sign out");
    expect(config.signedInStatusInline).toBe(true);
    expect(config.signedInStatusSignOut).toBe(true);
    expect(config.signedInStatus).toBeUndefined();
  });

  it("clears the sign out key when switching to plain always visible", async () => {
    const config = await pressWhosHereAndSave(
      { signedInStatusInline: true, signedInStatusSignOut: true },
      "Always visible",
    );
    expect(config.signedInStatusInline).toBe(true);
    expect(config.signedInStatusSignOut).toBeUndefined();
  });

  it("clears the sign out key when switching to the button or off", async () => {
    const button = await pressWhosHereAndSave(
      { signedInStatusInline: true, signedInStatusSignOut: true },
      "Button",
    );
    expect(button.signedInStatus).toBe(true);
    expect(button.signedInStatusInline).toBeUndefined();
    expect(button.signedInStatusSignOut).toBeUndefined();

    const off = await pressWhosHereAndSave(
      { signedInStatusInline: true, signedInStatusSignOut: true },
      "Off",
    );
    expect(off.signedInStatus).toBeUndefined();
    expect(off.signedInStatusInline).toBeUndefined();
    expect(off.signedInStatusSignOut).toBeUndefined();
  });

  it("shows an existing sign out config as that choice, and leaves older configs alone", async () => {
    const { unmount } = render(
      <SessionForm
        initialName="Kiosk"
        initialConfig={JSON.stringify({
          signedInStatusInline: true,
          signedInStatusSignOut: true,
        })}
        isMutationInFlight={false}
        onSubmit={vi.fn()}
      />,
    );
    const group = screen.getByRole("group", { name: "Who's here" });
    expect(
      within(group).getByRole("button", { name: "Visible + Sign out" }),
    ).toHaveAttribute("aria-pressed", "true");
    unmount();

    // A config saved before this option existed must still read as plain
    // always-visible, not as one that grew sign out buttons.
    render(
      <SessionForm
        initialName="Kiosk"
        initialConfig={JSON.stringify({ signedInStatusInline: true })}
        isMutationInFlight={false}
        onSubmit={vi.fn()}
      />,
    );
    const oldGroup = screen.getByRole("group", { name: "Who's here" });
    expect(
      within(oldGroup).getByRole("button", { name: "Always visible" }),
    ).toHaveAttribute("aria-pressed", "true");
    expect(
      within(oldGroup).getByRole("button", {
        name: "Visible + Sign out",
      }),
    ).toHaveAttribute("aria-pressed", "false");
  });
});

describe("SessionForm retired Confirm visitors option", () => {
  it("has no checkbox, and drops a stored value on save", async () => {
    const onSubmit = vi.fn();
    render(
      <SessionForm
        initialName="Kiosk"
        initialConfig={JSON.stringify({ guests: true, confirmVisitors: false })}
        isMutationInFlight={false}
        onSubmit={onSubmit}
      />,
    );
    expect(
      screen.queryByRole("checkbox", { name: /Confirm visitors/ }),
    ).not.toBeInTheDocument();
    await UserEvent.setup().click(screen.getByRole("button", { name: "Save" }));
    const formData = onSubmit.mock.calls[0][0] as FormData;
    expect(JSON.parse(formData.get("config") as string)).toEqual({
      guests: true,
    });
  });
});

describe("SessionForm Category search", () => {
  it.each([
    { name: "off to start with, left alone", initial: undefined, click: false },
    { name: "on to start with, left alone", initial: true, click: false },
    { name: "turned on", initial: undefined, click: true },
    { name: "turned off", initial: true, click: true },
  ])(
    "saves category search $name and preserves other settings",
    async ({ initial, click }) => {
      const checked = !!initial !== click;
      const onSubmit = vi.fn();
      render(
        <SessionForm
          initialName="Kiosk"
          initialConfig={JSON.stringify({
            guests: true,
            categorySearch: initial,
          })}
          isMutationInFlight={false}
          onSubmit={onSubmit}
        />,
      );
      const box = screen.getByRole("checkbox", { name: /Category search/ });
      expect(box).toHaveProperty("checked", !!initial);
      const user = UserEvent.setup();
      if (click) await user.click(box);
      await user.click(screen.getByRole("button", { name: "Save" }));
      const data = onSubmit.mock.calls[0][0] as FormData;
      expect(JSON.parse(data.get("config") as string)).toEqual(
        checked ? { guests: true, categorySearch: true } : { guests: true },
      );
    },
  );
});

describe("SessionForm Badges", () => {
  function renderForm(
    initialConfig: Record<string, unknown>,
    showGamification: boolean,
  ) {
    const onSubmit = vi.fn();
    render(
      <SessionForm
        initialName="Kiosk"
        initialConfig={JSON.stringify(initialConfig)}
        isMutationInFlight={false}
        onSubmit={onSubmit}
        showGamification={showGamification}
      />,
    );
    return onSubmit;
  }

  it("is not offered at a location without gamification", () => {
    renderForm({}, false);
    expect(
      screen.queryByRole("checkbox", { name: /Badges/ }),
    ).not.toBeInTheDocument();
  });

  it("leaves a hidden key alone on save", async () => {
    const onSubmit = renderForm({ gamification: true, guests: true }, false);
    await UserEvent.setup().click(screen.getByRole("button", { name: "Save" }));
    const formData = onSubmit.mock.calls[0][0] as FormData;
    expect(JSON.parse(formData.get("config") as string)).toEqual({
      gamification: true,
      guests: true,
    });
  });

  it.each([
    { initial: {}, saved: { gamification: true } },
    { initial: { gamification: true }, saved: {} },
  ])("toggles from $initial to $saved", async ({ initial, saved }) => {
    const onSubmit = renderForm(initial, true);
    const user = UserEvent.setup();
    await user.click(screen.getByRole("checkbox", { name: /Badges/ }));
    await user.click(screen.getByRole("button", { name: "Save" }));
    const formData = onSubmit.mock.calls[0][0] as FormData;
    expect(JSON.parse(formData.get("config") as string)).toEqual(saved);
  });
});

describe("SessionForm Date and time", () => {
  function renderForm(initialConfig: Record<string, unknown>) {
    const onSubmit = vi.fn();
    render(
      <SessionForm
        initialName="Kiosk"
        initialConfig={JSON.stringify(initialConfig)}
        isMutationInFlight={false}
        onSubmit={onSubmit}
      />,
    );
    const group = screen.getByRole("group", { name: "Date and time" });
    return {
      user: UserEvent.setup(),
      button: (name: string) => within(group).getByRole("button", { name }),
      save: async () => {
        await UserEvent.setup().click(
          screen.getByRole("button", { name: "Save" }),
        );
        const formData = onSubmit.mock.calls[0][0] as FormData;
        return JSON.parse(formData.get("config") as string);
      },
    };
  }

  it("is off when the config doesn't mention it", async () => {
    const { button, save } = renderForm({ guests: true });
    expect(button("Off")).toHaveAttribute("aria-pressed", "true");
    expect(await save()).toEqual({ guests: true });
  });

  it("stores true for the default format, and drops the key when turned off", async () => {
    const on = renderForm({});
    await on.user.click(on.button("Default"));
    expect(await on.save()).toEqual({ clock: true });
    cleanup();

    const off = renderForm({ clock: true });
    expect(off.button("Default")).toHaveAttribute("aria-pressed", "true");
    await off.user.click(off.button("Off"));
    expect(await off.save()).toEqual({});
  });

  it("starts a custom format from the default and stores the edit", async () => {
    const { user, button, save } = renderForm({});
    await user.click(button("Custom"));
    const input = screen.getByRole("textbox", { name: "Date and time format" });
    expect(input).toHaveValue("dddd D MMMM YYYY HH:mm z");
    await user.clear(input);
    await user.type(input, "HH:mm");
    expect(await save()).toEqual({ clock: "HH:mm" });
  });
});

describe("SessionForm Message size", () => {
  it.each([
    { initial: undefined, shown: "Normal", press: "Large", saved: "large" },
    { initial: "large", shown: "Large", press: "Normal", saved: undefined },
    { initial: "huge", shown: "Normal", press: "Normal", saved: undefined },
  ])(
    "reads $initial as $shown, and saves $press as $saved",
    async ({ initial, shown, press, saved }) => {
      const onSubmit = vi.fn();
      render(
        <SessionForm
          initialName="Kiosk"
          initialConfig={JSON.stringify({ guests: true, messageSize: initial })}
          isMutationInFlight={false}
          onSubmit={onSubmit}
        />,
      );
      const group = screen.getByRole("group", { name: "Message size" });
      expect(
        within(group).getByRole("button", { name: shown }),
      ).toHaveAttribute("aria-pressed", "true");
      const user = UserEvent.setup();
      await user.click(within(group).getByRole("button", { name: press }));
      await user.click(screen.getByRole("button", { name: "Save" }));
      const data = onSubmit.mock.calls[0][0] as FormData;
      expect(JSON.parse(data.get("config") as string)).toEqual(
        saved ? { guests: true, messageSize: saved } : { guests: true },
      );
    },
  );
});
