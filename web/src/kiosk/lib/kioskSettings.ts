const OLD_SETTINGS_KEY = "appSettings";
const SETTINGS_PREFIX = "kiosk_";

export type AppSettingsStorage = {
  /** `"key"` once this kiosk's key has been enrolled (anything else: not yet). */
  authMode?: string | null;
  [key: string]: unknown;
};

/**
 * The stored profile `profile` names, matched case-insensitively, else `profile` itself. Each profile has its own
 * key, so `/kiosk/Default` for a kiosk enrolled as `/kiosk/default` would otherwise start a new one, on its QR code.
 */
export function storedProfileName(profile: string): string {
  const wanted = `${SETTINGS_PREFIX}${profile}`.toLowerCase();
  for (let i = 0; i < localStorage.length; i++) {
    const key = localStorage.key(i);
    if (key?.toLowerCase() === wanted) {
      return key.slice(SETTINGS_PREFIX.length);
    }
  }
  return profile;
}

/** The persisted settings for a kiosk profile (`/kiosk/:profile`). */
export function readAppSettings(profile: string): AppSettingsStorage {
  let settingsJson = localStorage.getItem(`${SETTINGS_PREFIX}${profile}`);
  if (settingsJson == null) {
    settingsJson = localStorage.getItem(OLD_SETTINGS_KEY);
    if (settingsJson != null) {
      localStorage.removeItem(OLD_SETTINGS_KEY);
      localStorage.setItem(`${SETTINGS_PREFIX}${profile}`, settingsJson);
    } else {
      return {};
    }
  }

  try {
    const parsed = JSON.parse(settingsJson);
    if (parsed != null && typeof parsed === "object") {
      return parsed as AppSettingsStorage;
    }
  } catch (error) {
    console.error("Failed to parse app settings from localStorage", error);
  }

  return {};
}

export function writeAppSettings(
  profile: string,
  settings: AppSettingsStorage,
) {
  localStorage.setItem(
    `${SETTINGS_PREFIX}${profile}`,
    JSON.stringify(settings),
  );
}

/**
 * Record that this kiosk now authenticates with its enrolled key. The next load starts
 * straight in key mode.
 */
export function markKeyEnrolled(profile: string) {
  writeAppSettings(profile, { ...readAppSettings(profile), authMode: "key" });
}
