import { useState, type ChangeEvent } from "react";
import { FieldList, FormField } from "../../components/ui/FormField";
import { OptionList, OptionRow } from "../../components/ui/OptionList";
import TextInput from "../../components/ui/TextInput";
import Select from "../../components/ui/Select";
import { Button } from "../../components/ui/Button";
import { Muted } from "../../components/ui/Muted";
import { BetaBadge } from "./BetaBadge";
import KioskClock from "../../kiosk/components/KioskClock";
import {
  clockFormatFromConfig,
  DEFAULT_CLOCK_FORMAT,
} from "../../kiosk/lib/clockFormat";

interface SessionFormProps {
  initialName: string;
  initialConfig: string;
  isMutationInFlight: boolean;
  onSubmit: (formData: FormData) => void | Promise<void>;
  /**
   * When set, renders a Location <select> as the first field (name
   * "locationId") for the caller to read from the submitted FormData. Only the
   * QR-code kiosk enrollment form passes this — every other caller already has
   * a location from context and keeps it out of the form entirely.
   */
  locations?: ReadonlyArray<{ readonly id: string; readonly name: string }>;
  /**
   * Offer the Badges option. Only for a kiosk at a location with gamification
   * on: anywhere else the server ignores the key, so a box that did nothing
   * would only mislead. Off by default, so the enrollment form never shows it.
   */
  showGamification?: boolean;
}

type ConfigEditorMode = "basic" | "advanced";
type SessionMode = "scan" | "status";
type KioskTheme = "auto" | "light" | "dark";
type SignedInStatusMode = "off" | "button" | "inline" | "inlineSignOut";
type InterfaceMode = "auto" | "mouseKeyboard" | "touch";
/** `false` is off, `true` the default format, text a custom one. */
type ClockSetting = string | boolean;
type MessageSize = "normal" | "large";
type ConfigObject = Record<string, unknown>;

interface SegmentedControlProps<T extends string> {
  label: string;
  value: T;
  options: { value: T; label: string }[];
  onChange: (nextValue: T) => void;
}

interface ConfigEditorModeControlProps {
  configEditorMode: ConfigEditorMode;
  onSetEditorMode: (nextEditorMode: ConfigEditorMode) => void;
}

interface ThemeControlProps {
  theme: KioskTheme;
  onChange: (nextTheme: KioskTheme) => void;
}

interface BasicSessionModeFieldsProps {
  sessionMode: SessionMode;
  onChange: (nextMode: SessionMode) => void;
  theme: KioskTheme;
  onThemeChange: (next: KioskTheme) => void;
  guests: boolean;
  onGuestsChange: (next: boolean) => void;
  quickPickCategories: boolean;
  onQuickPickCategoriesChange: (next: boolean) => void;
  categorySearch: boolean;
  onCategorySearchChange: (next: boolean) => void;
  showGamification: boolean;
  gamification: boolean;
  onGamificationChange: (next: boolean) => void;
  interfaceMode: InterfaceMode;
  onInterfaceModeChange: (next: InterfaceMode) => void;
  signedInStatusMode: SignedInStatusMode;
  onSignedInStatusModeChange: (next: SignedInStatusMode) => void;
  clock: ClockSetting;
  onClockChange: (next: ClockSetting) => void;
  messageSize: MessageSize;
  onMessageSizeChange: (next: MessageSize) => void;
  configJson: string;
}

interface AdvancedConfigFieldsProps {
  configJson: string;
  onChange: (event: ChangeEvent<HTMLTextAreaElement>) => void;
}

interface SubmitRowProps {
  isMutationInFlight: boolean;
}

interface InitialConfigState {
  normalizedConfigJson: string;
}

function parseConfigObject(configText: string): ConfigObject {
  try {
    const parsed = JSON.parse(configText);
    if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
      return parsed as ConfigObject;
    }
  } catch {
    // Ignore parse errors and fall back to empty object.
  }

  return {};
}

function withSessionMode(
  config: ConfigObject,
  sessionMode: SessionMode,
): ConfigObject {
  const next = { ...config };
  if (sessionMode === "status") {
    next.status = true;
  } else {
    delete next.status;
  }
  return next;
}

function getSessionModeFromConfig(config: ConfigObject): SessionMode {
  return config.status ? "status" : "scan";
}

/**
 * Omits the key entirely for Auto rather than writing `theme: "auto"`, since an
 * omitted key already means auto to the kiosk (see `themeFromConfig` in
 * KioskMain) — matched by `getThemeFromConfig` below reading it back the same way.
 */
function withTheme(config: ConfigObject, theme: KioskTheme): ConfigObject {
  const next = { ...config };
  if (theme === "auto") {
    delete next.theme;
  } else {
    next.theme = theme;
  }
  return next;
}

/**
 * Mirrors the kiosk's own reading of the key (see `themeFromConfig` in
 * KioskMain): an omitted key is auto, `"dark"` is dark, and anything else is light.
 */
function getThemeFromConfig(config: ConfigObject): KioskTheme {
  if (config.theme === undefined || config.theme === "auto") {
    return "auto";
  }
  return config.theme === "dark" ? "dark" : "light";
}

function withGuests(config: ConfigObject, enabled: boolean): ConfigObject {
  const next = { ...config };
  if (enabled) {
    next.guests = true;
  } else {
    delete next.guests;
  }
  return next;
}

function getGuestsFromConfig(config: ConfigObject): boolean {
  return !!config.guests;
}

function withQuickPickCategories(
  config: ConfigObject,
  enabled: boolean,
): ConfigObject {
  const next = { ...config };
  if (enabled) {
    next.quickPickCategories = true;
  } else {
    delete next.quickPickCategories;
  }
  return next;
}

function getQuickPickCategoriesFromConfig(config: ConfigObject): boolean {
  return !!config.quickPickCategories;
}

function withCategorySearch(
  config: ConfigObject,
  enabled: boolean,
): ConfigObject {
  const next = { ...config };
  if (enabled) {
    next.categorySearch = true;
  } else {
    delete next.categorySearch;
  }
  return next;
}

function getCategorySearchFromConfig(config: ConfigObject): boolean {
  return !!config.categorySearch;
}

function withGamification(
  config: ConfigObject,
  enabled: boolean,
): ConfigObject {
  const next = { ...config };
  if (enabled) {
    next.gamification = true;
  } else {
    delete next.gamification;
  }
  return next;
}

// Strictly `true`: the server only counts a JSON boolean, so a stray truthy
// value must not show as ticked when it does nothing.
function getGamificationFromConfig(config: ConfigObject): boolean {
  return config.gamification === true;
}

/**
 * Omits the key for Auto, like `withTheme`: an omitted key already means auto
 * to the kiosk (see `interfaceModeFromConfig` in kiosk/lib/interfaceMode).
 */
function withInterfaceMode(
  config: ConfigObject,
  mode: InterfaceMode,
): ConfigObject {
  const next = { ...config };
  if (mode === "auto") {
    delete next.interfaceMode;
  } else {
    next.interfaceMode = mode;
  }
  return next;
}

/** Mirrors the kiosk's reading: anything unrecognised is auto. */
function getInterfaceModeFromConfig(config: ConfigObject): InterfaceMode {
  return config.interfaceMode === "mouseKeyboard" ||
    config.interfaceMode === "touch"
    ? config.interfaceMode
    : "auto";
}

/**
 * `signedInStatus` and `signedInStatusInline` (see ScanController) are two
 * independent config keys, but a button that opens the list you're already
 * looking at would be pointless, so the admin UI presents them as one
 * mutually-exclusive choice rather than two checkboxes whose
 * combination would need a hidden precedence rule. "Visible + Sign out" is the
 * always-visible list plus a third key, `signedInStatusSignOut`, which the
 * kiosk ignores without `signedInStatusInline`.
 */
function withSignedInStatusMode(
  config: ConfigObject,
  mode: SignedInStatusMode,
): ConfigObject {
  const next = { ...config };
  delete next.signedInStatus;
  delete next.signedInStatusInline;
  delete next.signedInStatusSignOut;
  if (mode === "button") {
    next.signedInStatus = true;
  } else if (mode === "inline") {
    next.signedInStatusInline = true;
  } else if (mode === "inlineSignOut") {
    // Sign out is a refinement of the always-visible list, so it rides on top of
    // `signedInStatusInline` rather than standing alone.
    next.signedInStatusInline = true;
    next.signedInStatusSignOut = true;
  }
  return next;
}

function getSignedInStatusModeFromConfig(
  config: ConfigObject,
): SignedInStatusMode {
  if (config.signedInStatusInline) {
    return config.signedInStatusSignOut ? "inlineSignOut" : "inline";
  }
  return config.signedInStatus ? "button" : "off";
}

function withClock(config: ConfigObject, clock: ClockSetting): ConfigObject {
  const next = { ...config };
  if (clock === false) {
    delete next.clock;
  } else {
    next.clock = clock;
  }
  return next;
}

/** Mirrors the kiosk's reading: anything unrecognised is off. */
function getClockFromConfig(config: ConfigObject): ClockSetting {
  return config.clock === true || typeof config.clock === "string"
    ? config.clock
    : false;
}

/** Omits the key for Normal, which is what an omitted key means to the kiosk. */
function withMessageSize(
  config: ConfigObject,
  size: MessageSize,
): ConfigObject {
  const next = { ...config };
  if (size === "normal") {
    delete next.messageSize;
  } else {
    next.messageSize = size;
  }
  return next;
}

/** Mirrors the kiosk's reading (ScanController): anything else is normal. */
function getMessageSizeFromConfig(config: ConfigObject): MessageSize {
  return config.messageSize === "large" ? "large" : "normal";
}

function initializeConfigState(initialConfig: string): InitialConfigState {
  const parsed = parseConfigObject(initialConfig);
  // The retired "Confirm visitors" option: the kiosk now always asks, so drop a
  // stored `confirmVisitors: false` rather than carry it forward.
  delete parsed.confirmVisitors;
  const sessionMode = getSessionModeFromConfig(parsed);
  const normalizedConfig = withSessionMode(parsed, sessionMode);

  return {
    normalizedConfigJson: JSON.stringify(normalizedConfig, null, 2),
  };
}

function LocationField({
  locations,
}: {
  locations: ReadonlyArray<{ readonly id: string; readonly name: string }>;
}) {
  return (
    <FormField label={<label htmlFor="locationId">Location</label>}>
      <Select name="locationId" id="locationId" required defaultValue="">
        <option value="" disabled>
          Select a location…
        </option>
        {locations.map((location) => (
          <option key={location.id} value={location.id}>
            {location.name}
          </option>
        ))}
      </Select>
    </FormField>
  );
}

function NameField({ initialName }: { initialName: string }) {
  return (
    <FormField label={<label htmlFor="name">Name</label>}>
      <TextInput
        type="text"
        name="name"
        id="name"
        defaultValue={initialName}
        required
      />
    </FormField>
  );
}

function SegmentedControl<T extends string>({
  label,
  value,
  options,
  onChange,
}: SegmentedControlProps<T>) {
  return (
    <div
      className="inline-grid max-w-full auto-cols-fr grid-flow-col overflow-hidden rounded-lg border border-line-strong"
      role="group"
      aria-label={label}
    >
      {options.map((option, index) => (
        <button
          key={option.value}
          className={`m-0 min-w-0 cursor-pointer rounded-none border-0 bg-surface-raised px-3 py-1.5 text-ink hover:bg-surface-sunken aria-pressed:bg-navy aria-pressed:text-surface aria-pressed:hover:bg-navy-active sm:min-w-23 ${index > 0 ? "border-l border-line-strong" : ""}`}
          type="button"
          onClick={() => onChange(option.value)}
          aria-pressed={value === option.value}
        >
          {option.label}
        </button>
      ))}
    </div>
  );
}

function ConfigEditorModeControl({
  configEditorMode,
  onSetEditorMode,
}: ConfigEditorModeControlProps) {
  return (
    <FormField label={<span>Config Editor</span>}>
      <SegmentedControl
        label="Config editor mode"
        value={configEditorMode}
        options={[
          { value: "basic", label: "Basic" },
          { value: "advanced", label: "Advanced" },
        ]}
        onChange={onSetEditorMode}
      />
    </FormField>
  );
}

function ThemeControl({ theme, onChange }: ThemeControlProps) {
  return (
    <FormField label={<span>Theme</span>}>
      <SegmentedControl
        label="Theme"
        value={theme}
        options={[
          { value: "auto", label: "Auto" },
          { value: "light", label: "Light" },
          { value: "dark", label: "Dark" },
        ]}
        onChange={onChange}
      />
      <Muted className="mt-1.5">
        Auto follows the device's own light/dark setting, which may require
        configuration of the browser and/or the operating system to work. Light
        and Dark pin the kiosk to that theme regardless of the device.
      </Muted>
    </FormField>
  );
}

function ClockControl({
  clock,
  onChange,
}: {
  clock: ClockSetting;
  onChange: (next: ClockSetting) => void;
}) {
  const format = clockFormatFromConfig(clock);
  return (
    <FormField label={<span>Date and time</span>}>
      <SegmentedControl
        label="Date and time"
        value={clock === false ? "off" : clock === true ? "default" : "custom"}
        options={[
          { value: "off", label: "Off" },
          { value: "default", label: "Default" },
          { value: "custom", label: "Custom" },
        ]}
        onChange={(mode) =>
          onChange(
            mode === "off"
              ? false
              : mode === "default"
                ? true
                : (format ?? DEFAULT_CLOCK_FORMAT),
          )
        }
      />
      {typeof clock === "string" && (
        <TextInput
          type="text"
          aria-label="Date and time format"
          value={clock}
          onChange={(e) => onChange(e.target.value)}
          maxLength={60}
          autoCapitalize="none"
          autoCorrect="off"
          spellCheck={false}
          className="mt-1.5"
        />
      )}
      <Muted className="mt-1.5">
        Shown at the top right of the kiosk, from the device's own clock and
        time zone.
        {format && (
          <>
            {" "}
            Looks like: <KioskClock format={format} />
          </>
        )}
      </Muted>
      {typeof clock === "string" && (
        <Muted className="mt-1.5">
          Day: dddd, ddd, DD, D. Month: MMMM, MMM, MM, M. Year: YYYY, YY.
          24-hour: HH, H. 12-hour: hh, h with A or a for AM/PM. Minutes: mm.
          Seconds: ss. Time zone: z. Put other words in [square brackets].
        </Muted>
      )}
    </FormField>
  );
}

function BasicSessionModeFields({
  sessionMode,
  onChange,
  guests,
  onGuestsChange,
  quickPickCategories,
  onQuickPickCategoriesChange,
  categorySearch,
  onCategorySearchChange,
  showGamification,
  gamification,
  onGamificationChange,
  interfaceMode,
  onInterfaceModeChange,
  signedInStatusMode,
  onSignedInStatusModeChange,
  clock,
  onClockChange,
  messageSize,
  onMessageSizeChange,
  configJson,
  theme,
  onThemeChange,
}: BasicSessionModeFieldsProps) {
  return (
    <>
      <FormField label={<span>Mode</span>}>
        <OptionList role="radiogroup" aria-label="Mode">
          <OptionRow
            input={
              <input
                type="radio"
                name="sessionMode"
                value="scan"
                checked={sessionMode === "scan"}
                onChange={() => onChange("scan")}
                className="mt-0.5"
              />
            }
            title="Scan"
            description="allow members to sign in and out on this computer (touchscreen or mouse and keyboard required)"
          />
          <OptionRow
            input={
              <input
                type="radio"
                name="sessionMode"
                value="status"
                checked={sessionMode === "status"}
                onChange={() => onChange("status")}
                className="mt-0.5"
              />
            }
            title="Status"
            description="show a live-updating non-interactive list of who is currently signed in at the unit along with how long they've been signed in for"
          />
        </OptionList>
        <input type="hidden" name="config" value={configJson} />
      </FormField>
      <ThemeControl theme={theme} onChange={onThemeChange} />
      {sessionMode === "scan" && (
        <FormField label={<span>Options</span>}>
          <OptionList>
            <OptionRow
              input={
                <input
                  type="checkbox"
                  checked={guests}
                  onChange={(e) => onGuestsChange(e.target.checked)}
                  className="mt-0.5"
                />
              }
              title={
                <span className="inline-flex items-center gap-2">
                  Guests
                  <BetaBadge />
                </span>
              }
              description="show a Guest button so non-members can be signed in and out by name without a membership record"
            />
            <OptionRow
              input={
                <input
                  type="checkbox"
                  checked={quickPickCategories}
                  onChange={(e) =>
                    onQuickPickCategoriesChange(e.target.checked)
                  }
                  className="mt-0.5"
                />
              }
              title="Quick pick categories"
              description="on the sign-out screen, show quick-pick buttons for the location's and the member's own recently-used categories before the full category list, so people converge on the same categories instead of picking slightly different ones each time"
            />
            <OptionRow
              input={
                <input
                  type="checkbox"
                  checked={categorySearch}
                  onChange={(e) => onCategorySearchChange(e.target.checked)}
                  className="mt-0.5"
                />
              }
              title="Category search"
              description="on the sign-out screen, add a search box so people can find a category by typing a few letters instead of tapping into each group"
            />
            {showGamification && (
              <OptionRow
                input={
                  <input
                    type="checkbox"
                    checked={gamification}
                    onChange={(e) => onGamificationChange(e.target.checked)}
                    className="mt-0.5"
                  />
                }
                title={
                  <span className="inline-flex items-center gap-2">
                    Badges
                    <BetaBadge />
                  </span>
                }
                description="count sign-ins and sign-outs at this kiosk towards members' badges, for members whose own unit has badges turned on"
              />
            )}
          </OptionList>
        </FormField>
      )}
      {sessionMode === "scan" && (
        <FormField label={<span>Interface</span>}>
          <SegmentedControl
            label="Interface"
            value={interfaceMode}
            options={[
              { value: "auto", label: "Auto" },
              { value: "mouseKeyboard", label: "Mouse & keyboard" },
              { value: "touch", label: "Touch" },
            ]}
            onChange={onInterfaceModeChange}
          />
          <Muted className="mt-1.5">
            Auto detects whether the kiosk is a touchscreen device (such as an
            iPad) and works for most kiosks — only change this if detection gets
            it wrong. Touch shows an on-screen number pad when the member ID
            field or the keypad button is tapped, instead of the device's own
            keyboard (guest sign-in still uses the device's keyboard for names).
            Mouse &amp; keyboard never shows the number pad.
          </Muted>
        </FormField>
      )}
      {sessionMode === "scan" && (
        <FormField label={<span>Who's here</span>}>
          <SegmentedControl
            label="Who's here"
            value={signedInStatusMode}
            options={[
              { value: "off", label: "Off" },
              { value: "button", label: "Button" },
              { value: "inline", label: "Always visible" },
              {
                value: "inlineSignOut",
                label: "Visible + Sign out",
              },
            ]}
            onChange={onSignedInStatusModeChange}
          />
          <Muted className="mt-1.5">
            Who's currently signed in at this location and how long they've been
            signed in for — the Status mode's information without giving up the
            kiosk to it. "Button" adds a button on the scan screen that opens
            the list; "Always visible" shows it beside the scan screen
            permanently, so it's visible at a glance without pressing anything.
            "Visible + Sign out" also adds a Sign out button to each member,
            which starts the usual sign-out steps for them — handy for signing
            out people who forgot to.
          </Muted>
        </FormField>
      )}
      {sessionMode === "scan" && (
        <ClockControl clock={clock} onChange={onClockChange} />
      )}
      {sessionMode === "scan" && (
        <FormField label={<span>Message size</span>}>
          <SegmentedControl
            label="Message size"
            value={messageSize}
            options={[
              { value: "normal", label: "Normal" },
              { value: "large", label: "Large" },
            ]}
            onChange={onMessageSizeChange}
          />
          <Muted className="mt-1.5">
            The size of the messages shown after someone signs in or out, or
            when something goes wrong. Large is easier to read on a big screen,
            but may be too big for a tablet.
          </Muted>
        </FormField>
      )}
    </>
  );
}

function AdvancedConfigFields({
  configJson,
  onChange,
}: AdvancedConfigFieldsProps) {
  return (
    <FormField label={<label htmlFor="config">Config (JSON object)</label>}>
      <textarea
        name="config"
        id="config"
        rows={8}
        value={configJson}
        onChange={onChange}
        spellCheck={false}
        className="w-full rounded-md border border-line p-2 font-mono text-sm"
      />
    </FormField>
  );
}

function SubmitRow({ isMutationInFlight }: SubmitRowProps) {
  return (
    <FormField>
      <Button type="submit" disabled={isMutationInFlight}>
        Save
      </Button>
    </FormField>
  );
}

export default function SessionForm({
  initialName,
  initialConfig,
  isMutationInFlight,
  onSubmit,
  locations,
  showGamification = false,
}: SessionFormProps) {
  const initialState = initializeConfigState(initialConfig);
  const [configEditorMode, setConfigEditorMode] =
    useState<ConfigEditorMode>("basic");
  const [configJson, setConfigJson] = useState<string>(
    initialState.normalizedConfigJson,
  );
  const parsedConfig = parseConfigObject(configJson);
  const sessionMode = getSessionModeFromConfig(parsedConfig);
  const guests = getGuestsFromConfig(parsedConfig);
  const quickPickCategories = getQuickPickCategoriesFromConfig(parsedConfig);
  const categorySearch = getCategorySearchFromConfig(parsedConfig);
  const gamification = getGamificationFromConfig(parsedConfig);
  const interfaceMode = getInterfaceModeFromConfig(parsedConfig);
  const signedInStatusMode = getSignedInStatusModeFromConfig(parsedConfig);
  const theme = getThemeFromConfig(parsedConfig);
  const clock = getClockFromConfig(parsedConfig);
  const messageSize = getMessageSizeFromConfig(parsedConfig);

  function setEditorMode(nextEditorMode: ConfigEditorMode) {
    if (configEditorMode === nextEditorMode) {
      return;
    }
    setConfigEditorMode(nextEditorMode);
  }

  function handleBasicSessionModeChange(nextMode: SessionMode) {
    const nextConfig = withSessionMode(parseConfigObject(configJson), nextMode);
    setConfigJson(JSON.stringify(nextConfig, null, 2));
  }

  function handleGuestsChange(enabled: boolean) {
    const nextConfig = withGuests(parseConfigObject(configJson), enabled);
    setConfigJson(JSON.stringify(nextConfig, null, 2));
  }

  function handleQuickPickCategoriesChange(enabled: boolean) {
    const nextConfig = withQuickPickCategories(
      parseConfigObject(configJson),
      enabled,
    );
    setConfigJson(JSON.stringify(nextConfig, null, 2));
  }

  function handleCategorySearchChange(enabled: boolean) {
    const nextConfig = withCategorySearch(
      parseConfigObject(configJson),
      enabled,
    );
    setConfigJson(JSON.stringify(nextConfig, null, 2));
  }

  function handleGamificationChange(enabled: boolean) {
    const nextConfig = withGamification(parseConfigObject(configJson), enabled);
    setConfigJson(JSON.stringify(nextConfig, null, 2));
  }

  function handleInterfaceModeChange(mode: InterfaceMode) {
    const nextConfig = withInterfaceMode(parseConfigObject(configJson), mode);
    setConfigJson(JSON.stringify(nextConfig, null, 2));
  }

  function handleSignedInStatusModeChange(mode: SignedInStatusMode) {
    const nextConfig = withSignedInStatusMode(
      parseConfigObject(configJson),
      mode,
    );
    setConfigJson(JSON.stringify(nextConfig, null, 2));
  }

  function handleThemeChange(nextTheme: KioskTheme) {
    const nextConfig = withTheme(parseConfigObject(configJson), nextTheme);
    setConfigJson(JSON.stringify(nextConfig, null, 2));
  }

  function handleClockChange(nextClock: ClockSetting) {
    const nextConfig = withClock(parseConfigObject(configJson), nextClock);
    setConfigJson(JSON.stringify(nextConfig, null, 2));
  }

  function handleMessageSizeChange(size: MessageSize) {
    const nextConfig = withMessageSize(parseConfigObject(configJson), size);
    setConfigJson(JSON.stringify(nextConfig, null, 2));
  }

  function handleAdvancedConfigChange(event: ChangeEvent<HTMLTextAreaElement>) {
    const nextConfigText = event.target.value;
    setConfigJson(nextConfigText);
  }

  return (
    <form action={onSubmit}>
      <FieldList>
        {locations != null && <LocationField locations={locations} />}
        <NameField initialName={initialName} />
        <ConfigEditorModeControl
          configEditorMode={configEditorMode}
          onSetEditorMode={setEditorMode}
        />
        {configEditorMode === "basic" && (
          <BasicSessionModeFields
            sessionMode={sessionMode}
            onChange={handleBasicSessionModeChange}
            guests={guests}
            onGuestsChange={handleGuestsChange}
            quickPickCategories={quickPickCategories}
            onQuickPickCategoriesChange={handleQuickPickCategoriesChange}
            categorySearch={categorySearch}
            onCategorySearchChange={handleCategorySearchChange}
            showGamification={showGamification}
            gamification={gamification}
            onGamificationChange={handleGamificationChange}
            interfaceMode={interfaceMode}
            onInterfaceModeChange={handleInterfaceModeChange}
            signedInStatusMode={signedInStatusMode}
            onSignedInStatusModeChange={handleSignedInStatusModeChange}
            clock={clock}
            onClockChange={handleClockChange}
            messageSize={messageSize}
            onMessageSizeChange={handleMessageSizeChange}
            configJson={configJson}
            theme={theme}
            onThemeChange={handleThemeChange}
          />
        )}
        {configEditorMode === "advanced" && (
          <AdvancedConfigFields
            configJson={configJson}
            onChange={handleAdvancedConfigChange}
          />
        )}
        <SubmitRow isMutationInFlight={isMutationInFlight} />
      </FieldList>
    </form>
  );
}
