import { graphql } from "react-relay";
import { fetchQuery } from "relay-runtime";
import type { IEnvironment } from "relay-runtime";
import type { KioskSessionFetcherQuery } from "./__generated__/KioskSessionFetcherQuery.graphql";
import type { KioskSession } from "./KioskSessionContext";
import { setEnvironmentInfo } from "../../lib/environmentInfo";
import { getCurrentEnvironment } from "../../lib/clientInfo";
import {
  recordServerContactFailure,
  recordServerContactSuccess,
} from "../lib/kioskServerStatus";
import { CLOCK_SKEW_RETRY_MS, getClockSkew } from "../lib/clockSkew";

const DEV = import.meta.env.MODE === "development";

/** How often the kiosk polls its session while nothing pushes changes to it. */
export const SESSION_REFRESH_INTERVAL_MS = DEV
  ? 20 * 1000 // dev: 20 seconds
  : 2 * 60 * 1000; // prod: 2 minutes

/**
 * How often it polls while its session channel is live: admin edits and
 * re-enrollment arrive as pushes then (see SessionPushListener), so the poll is
 * only the heartbeat — it keeps `last_contact` fresh (the admin status dot and
 * dashboard), pings the healthcheck URL, and proves the kiosk can
 * still authenticate. Their thresholds are sized for the prod interval, so the
 * shorter one elsewhere only makes them see a kiosk sooner.
 *
 * Only prod stretches it to 15 minutes: preprod, qa and test have few kiosks,
 * and checking in every 2 minutes there keeps their last contact fresh while a
 * release is being tried.
 */
export const LIVE_SESSION_REFRESH_INTERVAL_MS = DEV
  ? 60 * 1000 // dev: 1 minute
  : getCurrentEnvironment() === "prod"
    ? 15 * 60 * 1000 // prod: 15 minutes
    : 2 * 60 * 1000; // preprod, qa, test: 2 minutes

/** How often it retries until the server first answers, eg at boot before the network is up. */
export const UNREACHABLE_RETRY_MS = 15 * 1000;

/**
 * How soon it tries again after a refresh fails once the kiosk is on screen,
 * instead of waiting for the next ordinary poll (up to 16.5 minutes on prod while
 * pushes are live). Splayed by up to 10% like the polls, so always within 2
 * minutes: one network blip then leaves `last_contact` at most a couple of
 * minutes staler than usual, well inside any offline alert's threshold.
 */
export const FAILED_REFRESH_RETRY_MS = DEV
  ? 20 * 1000 // dev: 20 seconds
  : 90 * 1000; // prod: 90 seconds

// `environment` is handed to setEnvironmentInfo() whole rather than read field by
// field, so the lint rule can't see the usage. See the same disable in
// admin/components/UserInfoProvider.tsx.
/* eslint-disable relay/unused-fields */
const kioskRefreshQuery = graphql`
  query KioskSessionFetcherQuery {
    session {
      id
      name
      config
      version
      keyExpiresAt
      location {
        id
        name
      }
    }
    environment {
      gitRev
      isProdDb
    }
  }
`;
/* eslint-enable relay/unused-fields */

export interface KioskSessionFetcher {
  /** Refresh now instead of at the next scheduled poll (then carry on as usual).
   * If a refresh is already in flight, another follows straight after it. */
  refreshNow: () => void;
  /** Whether session changes are currently being pushed: the poll stretches to
   * LIVE_SESSION_REFRESH_INTERVAL_MS while they are. Losing the push brings the
   * next poll forward to no later than the ordinary interval from now. */
  setPushLive: (live: boolean) => void;
  stop: () => void;
}

export default function startKioskSessionFetcher({
  environment,
  setSession,
  onUnreachable,
  pushLive: initialPushLive = false,
}: {
  environment: IEnvironment;
  setSession: (session: KioskSession | null) => void;
  /** Before the server has first answered: a refresh failed for any reason but the
   * device's clock and the next is due at `retryAt` (`Date.now()` milliseconds), or
   * `null` once that next one is in flight. */
  onUnreachable?: (retryAt: number | null) => void;
  /** Whether session changes are already being pushed when this starts. */
  pushLive?: boolean;
}): KioskSessionFetcher {
  let timeoutId: number | null = null;
  let isCancelled = false;
  let inFlight = false;
  // Set when `refreshNow` is asked for while a refresh is already in flight: that
  // one may have been answered before whatever prompted the ask, so another
  // follows as soon as it lands.
  let refreshAgain = false;
  let pushLive = initialPushLive;
  let answered = false;
  let failedUnanswered = false;
  // When the scheduled refresh is due, as `Date.now()` milliseconds.
  let dueAt: number | null = null;

  const scheduleIn = (delayMs: number) => {
    if (timeoutId !== null) {
      window.clearTimeout(timeoutId);
    }
    dueAt = Date.now() + delayMs;
    timeoutId = window.setTimeout(() => {
      timeoutId = null;
      dueAt = null;
      refresh();
    }, delayMs);
  };

  const scheduleRefresh = (afterFailure = false) => {
    if (isCancelled) {
      return;
    }

    const pollMs = pushLive
      ? LIVE_SESSION_REFRESH_INTERVAL_MS
      : SESSION_REFRESH_INTERVAL_MS;
    const intervalMs = afterFailure
      ? Math.min(pollMs, FAILED_REFRESH_RETRY_MS)
      : pollMs;
    const splayAmountMs = intervalMs * 0.1;
    const splayMultiplier = Math.random() * 2 - 1;
    scheduleIn(Math.max(0, intervalMs + splayAmountMs * splayMultiplier));
  };

  const refresh = () => {
    if (isCancelled || inFlight) {
      return;
    }

    inFlight = true;
    if (failedUnanswered && !answered) {
      onUnreachable?.(null);
    }
    fetchQuery<KioskSessionFetcherQuery>(
      environment,
      kioskRefreshQuery,
      {},
      { fetchPolicy: "network-only" },
    )
      .toPromise()
      .then((response) => {
        inFlight = false;
        answered = true;
        recordServerContactSuccess(response?.session?.keyExpiresAt ?? null);
        if (isCancelled) {
          return;
        }

        if (response?.environment) {
          setEnvironmentInfo(response.environment);
        }

        const refreshedSession = response?.session
          ? {
              id: response.session.id,
              name: response.session.name,
              config: response.session.config ?? {},
              version: response.session.version,
              location: {
                id: response.session.location.id,
                name: response.session.location.name,
              },
            }
          : null;
        setSession(refreshedSession);

        scheduleNext();
      })
      .catch((error) => {
        console.log("Failed to refresh kiosk session: ", error);
        recordServerContactFailure(error);
        inFlight = false;
        if (isCancelled) {
          return;
        }

        if (getClockSkew() !== null) {
          // Refused for the device's clock: try again soon, so the kiosk is back in
          // use shortly after someone fixes it rather than at the next ordinary poll.
          refreshAgain = false;
          scheduleIn(CLOCK_SKEW_RETRY_MS);
          return;
        }
        if (!answered) {
          // Nothing on screen yet: try again soon, not at the next ordinary poll.
          failedUnanswered = true;
          refreshAgain = false;
          scheduleIn(UNREACHABLE_RETRY_MS);
          onUnreachable?.(dueAt);
          return;
        }
        // Already on screen: try again soon rather than at the next ordinary
        // poll, so one failed check-in can't leave the next a full interval away.
        scheduleNext(true);
      });
  };

  const scheduleNext = (afterFailure = false) => {
    if (refreshAgain) {
      refreshAgain = false;
      refresh();
    } else {
      scheduleRefresh(afterFailure);
    }
  };

  refresh();

  return {
    refreshNow: () => {
      if (isCancelled) {
        return;
      }
      if (inFlight) {
        refreshAgain = true;
        return;
      }
      if (timeoutId !== null) {
        window.clearTimeout(timeoutId);
        timeoutId = null;
        dueAt = null;
      }
      refresh();
    },
    setPushLive: (live) => {
      if (isCancelled || live === pushLive) {
        return;
      }
      pushLive = live;
      // A long wait scheduled while pushes were arriving would now leave changes
      // unseen for up to 15 minutes; bring it forward. Going live needs nothing:
      // the next scheduled refresh picks the longer interval itself.
      if (
        !live &&
        dueAt !== null &&
        dueAt - Date.now() > SESSION_REFRESH_INTERVAL_MS
      ) {
        scheduleRefresh();
      }
    },
    stop: () => {
      console.log("Cancelling kiosk session fetcher");
      isCancelled = true;
      if (timeoutId !== null) {
        window.clearTimeout(timeoutId);
      }
    },
  };
}
