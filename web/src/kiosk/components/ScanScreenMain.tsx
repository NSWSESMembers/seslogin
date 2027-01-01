import type {
  TransactionState,
  Transaction as TransactionType,
  TransactionLoading as TransactionLoadingType,
  TransactionSignedIn as TransactionSignedInType,
  TransactionSignedOut as TransactionSignedOutType,
  TransactionError as TransactionErrorType,
  TransactionAborted as TransactionAbortedType,
  TrophyChange,
} from "../ScanState";
import { formatTime, formatDayDateTime } from "../../lib/time";
import type { CSSProperties } from "react";
import {
  useCallback,
  useEffect,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import { BadgeIcon } from "../../lib/badgeIcons";
import { scanViewProps, type ScreenPosition } from "../../styles";
import { inputBase } from "../../components/ui/inputStyles";
import { Button } from "../../components/ui/Button";
import {
  isScanFocusSuspended,
  onScanFocusSuspendedChange,
} from "../lib/scanFocusLeases";
import ScanNumberPadDialog from "./ScanNumberPadDialog";
// The input caps typing at the member ID length; the number pad has to enforce
// it itself, because setting `value` from script bypasses `maxLength`.
import { MEMBER_ID_LENGTH } from "../../lib/memberId";
import ScanSignedInPanel from "./ScanSignedInPanel";
import { useNonProdDb } from "../../lib/environmentInfo";

// ensure this is less than the transaction timeout in ScanState
const FINALIZED_TRANSACTION_TIMEOUT_MS = 10_000;
const FINALIZED_TRANSACTION_FADE_MS = 1_000;
// How long a half-typed member ID is left in the input before it is discarded.
const SCAN_INPUT_CLEAR_TIMEOUT_MS = 10_000;
// How long after the input loses focus before the scan screen takes it back, so
// a scan is never typed into nothing. Suspended while an overlay holds a scan
// focus lease — see ../lib/scanFocusLeases.
const SCAN_INPUT_REFOCUS_TIMEOUT_MS = 2_000;

// Confetti is pure decoration on a fixed warm backdrop, so these stay literal
// rather than becoming @theme tokens — nothing else can reuse them and they have
// no light/dark counterpart.
const CONFETTI_COLORS = [
  "#ff5f6d",
  "#ffd166",
  "#4ecdc4",
  "#5c7cfa",
  "#f8961e",
  "#ffffff",
] as const;

// The `group-data-large/messages` variants are the kiosk's "Message size: Large"
// setting, which TransactionList puts on the list as `data-large`.
const transactionBase =
  "inline-block w-[800px] max-w-full rounded-md p-2.5 text-xl transition-opacity duration-1000 group-data-large/messages:w-[900px] group-data-large/messages:rounded-xl group-data-large/messages:p-6 group-data-large/messages:text-5xl";
const loadingSpinnerBase =
  "-mt-1.5 ml-2 inline-block size-[18px] rounded-full border-2 border-line border-t-menu align-middle opacity-0 group-data-large/messages:-mt-2 group-data-large/messages:ml-4 group-data-large/messages:size-[36px] group-data-large/messages:border-4";

function TransactionList(props: {
  transactionState: TransactionState;
  large?: boolean;
}) {
  const [now, setNow] = useState(() => Date.now());

  useEffect(() => {
    const intervalId = window.setInterval(() => {
      setNow(Date.now());
    }, 250);

    return () => {
      window.clearInterval(intervalId);
    };
  }, []);

  return (
    <div
      className="group/messages mt-12.5"
      data-testid="kiosk-messages"
      data-large={props.large || undefined}
    >
      {props.transactionState.transactions
        .filter((t) => {
          if (
            t.status !== "SIGNED_IN" &&
            t.status !== "SIGNED_OUT" &&
            t.status !== "ERROR"
          ) {
            return true;
          }

          if (t.finalizedTime === undefined) {
            return true;
          }

          const elapsedMs = now - t.finalizedTime.getTime();
          return elapsedMs < FINALIZED_TRANSACTION_TIMEOUT_MS;
        })
        .map((t, idx) => {
          let isFading = false;
          if (
            t.status === "SIGNED_IN" ||
            t.status === "SIGNED_OUT" ||
            t.status === "ERROR"
          ) {
            const elapsedMs =
              t.finalizedTime === undefined
                ? 0
                : now - t.finalizedTime.getTime();
            isFading =
              elapsedMs >=
              FINALIZED_TRANSACTION_TIMEOUT_MS - FINALIZED_TRANSACTION_FADE_MS;
          }

          return (
            <Transaction
              key={t.uuid || idx}
              transaction={t}
              isFading={isFading}
            />
          );
        })}
    </div>
  );
}

function TransactionLoading(props: { transaction: TransactionLoadingType }) {
  return (
    <p className="my-4">
      <span
        className={`${transactionBase} bg-yellow-300 dark:bg-yellow-700 dark:text-white`}
      >
        Fetching information for{" "}
        {props.transaction.name ?? props.transaction.memberId}
      </span>
      <span
        className={`${loadingSpinnerBase} animate-spin opacity-100 motion-reduce:animate-none`}
      ></span>
    </p>
  );
}

function TransactionSignedIn(props: {
  transaction: TransactionSignedInType;
  isFading: boolean;
}) {
  const { transaction: txn, isFading } = props;
  return (
    <p className="my-4">
      <span
        className={`${transactionBase} bg-green-300 dark:bg-green-700 dark:text-white ${isFading ? "opacity-0" : ""}`}
      >
        <span className="font-bold">
          {txn.person.firstName} {txn.person.lastName}
        </span>{" "}
        signed in at {formatTime(txn.startTime)}
        <BadgeCelebration badges={txn.awardedBadges} />
        <TrophyChanges changes={txn.trophyChanges} />
      </span>
      <span className={loadingSpinnerBase}></span>
    </p>
  );
}

function TransactionSignedOut(props: {
  transaction: TransactionSignedOutType;
  isFading: boolean;
}) {
  const { transaction: txn, isFading } = props;
  // if startTime is not the current day, show the date
  const startTimeStr =
    txn.startTime.toDateString() === new Date().toDateString()
      ? formatTime(txn.startTime)
      : formatDayDateTime(txn.startTime);
  const endTimeStr =
    txn.endTime === undefined
      ? "?"
      : txn.endTime.toDateString() === new Date().toDateString()
        ? formatTime(txn.endTime)
        : formatDayDateTime(txn.endTime);
  return (
    <p className="my-4">
      <span
        className={`${transactionBase} bg-green-300 dark:bg-green-700 dark:text-white ${isFading ? "opacity-0" : ""}`}
      >
        <span className="font-bold">
          {txn.person.firstName} {txn.person.lastName}
        </span>{" "}
        signed out: {startTimeStr} &ndash; {endTimeStr}
        <BadgeCelebration badges={txn.awardedBadges} />
        <TrophyChanges changes={txn.trophyChanges} />
      </span>
      <span className={loadingSpinnerBase}></span>
    </p>
  );
}

/**
 * The unit trophies a member just took, or took or lost since their last scan:
 * one line each, taken in the badge colour, lost in plain text.
 */
function TrophyChanges(props: {
  changes: ReadonlyArray<TrophyChange> | null | undefined;
}) {
  if (!props.changes || props.changes.length === 0) return null;
  return (
    <span className="mt-2 flex flex-col gap-1.5 text-left">
      {props.changes.map((change) => {
        const taken = change.kind === "TAKEN";
        const from = change.otherPersonName
          ? taken
            ? ` from ${change.otherPersonName}`
            : ` ${change.otherPersonName} took it`
          : "";
        return (
          <span
            key={`${change.locationName}-${change.trophyId}-${change.kind}`}
            className={`block rounded-lg px-3 py-2 text-base group-data-large/messages:text-3xl ${
              taken
                ? "bg-badge-accent text-white"
                : "bg-white/70 text-ink dark:bg-black/30 dark:text-white"
            }`}
          >
            <span className="block text-xs font-semibold tracking-[0.08em] uppercase group-data-large/messages:text-xl">
              {taken ? "Trophy taken" : "Trophy lost"} · {change.locationName}
            </span>
            <span className="font-bold">{change.name}</span>
            {taken
              ? ` · ${change.valueLabel}${from}`
              : ` ·${from} with ${change.valueLabel}`}
          </span>
        );
      })}
    </span>
  );
}

function BadgeCelebration(props: {
  badges:
    | ReadonlyArray<{
        id: string;
        name: string;
        description: string;
        tier: string;
      }>
    | null
    | undefined;
}) {
  type ConfettiPiece = {
    id: number;
    style: CSSProperties;
  };

  const [confettiPieces, setConfettiPieces] = useState<ConfettiPiece[]>([]);
  const [dismissedBadgeSignature, setDismissedBadgeSignature] = useState<
    string | null
  >(null);
  const audioFanfairRef = useRef<HTMLAudioElement | null>(null);
  const lastBadgeSignatureRef = useRef<string | null>(null);
  const badgeCount = props.badges?.length ?? 0;
  const badgeSignature =
    props.badges?.map((badge) => badge.id).join("|") ?? null;

  useEffect(() => {
    audioFanfairRef.current = new Audio("/audio/fanfair.mp3");
  }, []);

  useEffect(() => {
    if (!props.badges || props.badges.length === 0) {
      lastBadgeSignatureRef.current = null;
      return;
    }

    if (lastBadgeSignatureRef.current === badgeSignature) {
      return;
    }

    lastBadgeSignatureRef.current = badgeSignature;
    const audioFanfair = audioFanfairRef.current;
    if (audioFanfair) {
      audioFanfair.currentTime = 0;
      void audioFanfair.play().catch(() => undefined);
    }

    const burstCount = Math.max(24, props.badges.length * 16);
    setConfettiPieces(
      Array.from({ length: burstCount }, (_, id) => {
        const launchFromRight = id % 2 === 1;
        const horizontalOffset = 10 + Math.random() * 28;

        return {
          id,
          style: {
            "--confetti-origin-left": launchFromRight ? "auto" : "28px",
            "--confetti-origin-right": launchFromRight ? "28px" : "auto",
            "--confetti-x": `${launchFromRight ? -horizontalOffset : horizontalOffset}vw`,
            "--confetti-y": `${-22 - Math.random() * 42}vh`,
            "--confetti-rotation": `${-720 + Math.random() * 1440}deg`,
            "--confetti-delay": `${Math.random() * 160}ms`,
            "--confetti-duration": `${1200 + Math.random() * 900}ms`,
            "--confetti-size": `${6 + Math.random() * 8}px`,
            "--confetti-color": CONFETTI_COLORS[id % CONFETTI_COLORS.length],
          } as CSSProperties,
        };
      }),
    );

    const timeoutId = window.setTimeout(() => {
      setConfettiPieces([]);
    }, 2_600);

    return () => {
      window.clearTimeout(timeoutId);
    };
  }, [badgeSignature, props.badges]);

  if (
    !props.badges ||
    props.badges.length === 0 ||
    badgeSignature === dismissedBadgeSignature
  ) {
    return null;
  }

  return (
    <span
      className="fixed inset-0 isolate z-80 overflow-hidden"
      aria-live="polite"
    >
      <span
        className="fixed inset-0 z-0 cursor-pointer bg-[radial-gradient(circle_at_center,rgba(255,239,191,0.24)_0%,rgba(0,0,0,0.45)_65%,rgba(0,0,0,0.62)_100%)] backdrop-blur-[3px]"
        aria-hidden="true"
        onClick={() => {
          setDismissedBadgeSignature(badgeSignature);
        }}
      />
      <span
        className="pointer-events-none fixed inset-0 z-1 overflow-visible"
        aria-hidden="true"
      >
        {confettiPieces.map((piece) => (
          <span
            key={piece.id}
            className="absolute right-(--confetti-origin-right,auto) bottom-6.5 left-(--confetti-origin-left,28px) h-[calc(var(--confetti-size)*0.55)] w-(--confetti-size) origin-center animate-badge-confetti rounded-full bg-(--confetti-color) opacity-0 shadow-[0_0_10px_rgba(255,255,255,0.22)] motion-reduce:animate-none motion-reduce:opacity-0"
            style={piece.style}
          />
        ))}
      </span>
      <span className="fixed top-1/2 left-1/2 z-3 flex max-h-[calc(100vh-40px)] w-[min(880px,calc(100vw-32px))] -translate-1/2 flex-col items-stretch gap-3.5 overflow-auto rounded-3xl border-2 border-[rgba(255,228,170,0.45)] bg-linear-to-b from-[rgba(255,251,238,0.98)] to-[rgba(255,240,209,0.98)] px-6.5 pt-6 pb-5.5 shadow-[0_30px_80px_rgba(0,0,0,0.38),0_0_0_1px_rgba(255,255,255,0.5)_inset]">
        <span className="font-title text-sm font-bold tracking-[0.14em] text-celebrate-eyebrow uppercase">
          Badge awarded
        </span>
        <span className="font-title text-[clamp(2rem,4vw,3.6rem)] leading-[1.02] font-bold text-badge-accent [text-shadow:0_1px_0_rgba(255,255,255,0.7)]">
          {badgeCount} {badgeCount === 1 ? "badge" : "badges"} unlocked
        </span>
        <span className="grid grid-cols-[repeat(auto-fit,minmax(260px,1fr))] gap-3">
          {props.badges.map((badge) => (
            <span
              key={badge.id}
              className="grid animate-badge-pop grid-cols-[54px_1fr] items-center gap-x-2.5 rounded-[18px] border-2 border-celebrate-border bg-linear-[120deg] from-[#fff3d8] via-[#ffe7c6] via-60% to-[#ffd59e] px-4 py-3.5 shadow-[0_10px_24px_rgba(212,124,47,0.22)] motion-reduce:animate-none"
            >
              <span className="inline-flex size-13 items-center justify-center">
                <BadgeIcon
                  badgeId={badge.id}
                  badgeName={badge.name}
                  className="block size-12"
                />
              </span>
              <span className="min-w-0">
                <span className="block text-base font-bold text-celebrate-title">
                  New badge: {badge.name}
                </span>
                <span className="block text-base leading-[1.35] text-celebrate-body">
                  {badge.description
                    ? `${badge.tier} tier - ${badge.description}`
                    : `${badge.tier} tier`}
                </span>
              </span>
            </span>
          ))}
        </span>
      </span>
    </span>
  );
}

function TransactionError(props: {
  transaction: TransactionErrorType | TransactionAbortedType;
  isFading: boolean;
}) {
  const { transaction: txn, isFading } = props;
  return (
    <p className="my-4">
      <span
        className={`${transactionBase} bg-red-300 dark:bg-red-700 dark:text-white ${isFading ? "opacity-0" : ""}`}
      >
        <span className="font-bold">Error:</span> {txn.message}
      </span>
      <span className={loadingSpinnerBase}></span>
    </p>
  );
}

function Transaction(props: {
  transaction: TransactionType;
  isFading: boolean;
}) {
  const { transaction: txn, isFading } = props;

  if (txn.status === "LOADING") {
    return <TransactionLoading transaction={txn} />;
  } else if (txn.status === "SIGNED_IN") {
    return <TransactionSignedIn transaction={txn} isFading={isFading} />;
  } else if (txn.status === "SIGNED_OUT") {
    return <TransactionSignedOut transaction={txn} isFading={isFading} />;
  } else if (txn.status === "ERROR") {
    return <TransactionError transaction={txn} isFading={isFading} />;
  } else {
    throw new Error("Unknown transaction status");
  }
}

export default function ScanScreenMain(props: {
  screenPosition: ScreenPosition;
  submitDisabled: boolean;
  transactionState: TransactionState;
  onSubmit: (memberId: string) => Promise<void>;
  validateMemberId: (memberId: string) => boolean;
  onFocusInputReady?: (focusInput: () => void) => void;
  guestsEnabled?: boolean;
  onOpenGuestDialog?: () => void;
  /** The kiosk is driven by touch (the session's resolved interface mode):
   * offer the on-screen number pad, open it from a tap on the member ID input,
   * and keep the system keyboard from coming up for that input. */
  touchInput?: boolean;
  statusEnabled?: boolean;
  onOpenStatusDialog?: () => void;
  signedInInline?: boolean;
  /** Start sign-out for a member picked from the always-visible list. */
  onSignOutFromList?: (periodId: string, name: string) => void;
  /** True while a sign-out is already being started or is on screen. */
  signOutFromListDisabled?: boolean;
  /** Show the sign-in, sign-out and error messages in larger text. */
  largeMessages?: boolean;
}) {
  const {
    onFocusInputReady,
    onSubmit,
    screenPosition,
    submitDisabled,
    validateMemberId,
    guestsEnabled,
    onOpenGuestDialog,
    touchInput,
    statusEnabled,
    onOpenStatusDialog,
    signedInInline,
    onSignOutFromList,
    signOutFromListDisabled,
    largeMessages,
  } = props;
  const nonProdDb = useNonProdDb();
  const inputRef = useRef<HTMLInputElement>(null);
  const refocusTimeoutIdRef = useRef<number | null>(null);
  const clearTimeoutIdRef = useRef<number | null>(null);
  const [padOpen, setPadOpenState] = useState(false);
  // The same flag, readable from the timers and callbacks below that outlive
  // the render they were created in.
  const padOpenRef = useRef(false);
  // A mirror of the input's text, kept only for what React has to render from
  // it: the pad's own digit display, and whether the button beside the input is
  // the submit arrow or the one that opens the pad. The input itself stays the
  // source of truth — every edit goes through it first.
  const [memberIdText, setMemberIdText] = useState("");
  const focusSuspended = useSyncExternalStore(
    onScanFocusSuspendedChange,
    isScanFocusSuspended,
  );

  const clearRefocusTimeout = useCallback(() => {
    if (refocusTimeoutIdRef.current !== null) {
      window.clearTimeout(refocusTimeoutIdRef.current);
      refocusTimeoutIdRef.current = null;
    }
  }, []);

  const clearInputTimeout = useCallback(() => {
    if (clearTimeoutIdRef.current !== null) {
      window.clearTimeout(clearTimeoutIdRef.current);
      clearTimeoutIdRef.current = null;
    }
  }, []);

  // Read the lease state live rather than through the render snapshot: this runs
  // from timers and callbacks that outlive the render they were created in.
  //
  // The input is also left alone while the number pad is open. On a touch
  // screen (an iPad) focusing it brings up the system keyboard over the pad, so
  // the pad keeps focus out of the input and takes keyboard input itself — see
  // ScanNumberPadDialog.
  const focusInput = useCallback(() => {
    clearRefocusTimeout();
    if (isScanFocusSuspended() || padOpenRef.current) {
      return;
    }
    inputRef.current?.focus();
  }, [clearRefocusTimeout]);

  // Take focus back after SCAN_INPUT_REFOCUS_TIMEOUT_MS rather than now. Also
  // used when the pad closes: iOS shows its keyboard for a focus() made while
  // handling a tap (and WebKit carries that tap through timers shorter than a
  // second), so refocusing straight from the pad's Close or Confirm key would
  // swap the pad for the system keyboard.
  const scheduleRefocus = useCallback(() => {
    clearRefocusTimeout();
    if (isScanFocusSuspended() || padOpenRef.current) {
      return;
    }
    refocusTimeoutIdRef.current = window.setTimeout(() => {
      refocusTimeoutIdRef.current = null;
      // Re-checked here as well as above: the blur that started this timer is
      // what hands focus to an overlay, so the overlay's lease is usually not
      // registered yet when the timer is scheduled.
      if (isScanFocusSuspended() || padOpenRef.current) {
        return;
      }
      if (
        inputRef.current !== null &&
        document.activeElement !== inputRef.current
      ) {
        inputRef.current.focus();
      }
    }, SCAN_INPUT_REFOCUS_TIMEOUT_MS);
  }, [clearRefocusTimeout]);

  const setPadOpen = useCallback(
    (open: boolean) => {
      padOpenRef.current = open;
      setPadOpenState(open);
      if (open) {
        clearRefocusTimeout();
        inputRef.current?.blur();
      }
    },
    [clearRefocusTimeout],
  );

  const syncMemberIdText = useCallback(() => {
    setMemberIdText(inputRef.current?.value ?? "");
  }, []);

  const clearInput = useCallback(() => {
    if (inputRef.current !== null) {
      inputRef.current.value = "";
    }
    syncMemberIdText();
  }, [syncMemberIdText]);

  const scheduleInputClearTimeout = useCallback(() => {
    clearInputTimeout();
    clearTimeoutIdRef.current = window.setTimeout(() => {
      clearInput();
      clearTimeoutIdRef.current = null;
    }, SCAN_INPUT_CLEAR_TIMEOUT_MS);
  }, [clearInputTimeout, clearInput]);

  // Focus on mount, and take focus back whenever the last overlay closes.
  useEffect(() => {
    if (focusSuspended) {
      clearRefocusTimeout();
      return;
    }
    focusInput();
  }, [clearRefocusTimeout, focusInput, focusSuspended]);

  useEffect(() => {
    return () => {
      clearRefocusTimeout();
      clearInputTimeout();
    };
  }, [clearInputTimeout, clearRefocusTimeout]);

  useEffect(() => {
    onFocusInputReady?.(focusInput);
  }, [focusInput, onFocusInputReady]);

  // Every way of submitting ends up here — the button beside the input, Enter in
  // the input (a barcode scanner's trailing newline included) and the pad's own
  // Enter key — so the pad closing on submit is a property of submitting rather
  // than of the key that was pressed.
  async function submitMemberId(rawMemberId: string) {
    const memberId = rawMemberId.trim();
    const refocus = padOpenRef.current ? scheduleRefocus : focusInput;
    setPadOpen(false);
    if (memberId === "") {
      // Ignore empty submissions (e.g. Enter pressed on a blank/whitespace input)
      // so we never fire scanRegister2 with an empty registration number.
      refocus();
      return;
    }

    clearInput();

    const isValidMemberId = validateMemberId(memberId);

    if (!isValidMemberId) {
      refocus();
      return;
    }

    await onSubmit(memberId);
  }

  async function handleSubmit(data: FormData) {
    await submitMemberId((data.get("id") as string) ?? "");
  }

  // The number pad edits the input's value directly rather than holding the
  // typed ID in state: the input stays the single source of truth, so a pad
  // press, a barcode scan and a keyboard (which the pad routes here while it is
  // open) can be mixed on the same entry. Each press also restarts the clear
  // timeout, which only an `onChange` from real typing would otherwise do — a
  // half-tapped ID left on screen is discarded on the same timer as a
  // half-typed one.
  function handleNumberPadDigit(digit: string) {
    const input = inputRef.current;
    if (input === null || input.value.length >= MEMBER_ID_LENGTH) {
      return;
    }
    input.value = input.value + digit;
    syncMemberIdText();
    scheduleInputClearTimeout();
  }

  function handleNumberPadDelete() {
    const input = inputRef.current;
    if (input === null) {
      return;
    }
    input.value = input.value.slice(0, -1);
    syncMemberIdText();
    scheduleInputClearTimeout();
  }

  function handleNumberPadSubmit() {
    clearInputTimeout();
    submitMemberId(inputRef.current?.value ?? "");
  }

  const showPadButton = !!touchInput && memberIdText === "";

  const mainColumn = (
    <>
      <p className="mt-25 mb-4 text-3xl">Please enter or scan your SES ID</p>

      {/* noValidate: the input's `pattern` is only there to pick the iOS
          number keyboard, and must not block a submit — a bad ID goes through
          validateMemberId so the kiosk reports it the usual way. */}
      <form
        autoComplete="off"
        noValidate
        onSubmit={(submitEvent) => {
          submitEvent.preventDefault();
          handleSubmit(new FormData(submitEvent.target));
        }}
      >
        <input
          ref={inputRef}
          type="text"
          name="id"
          maxLength={MEMBER_ID_LENGTH}
          className={`${inputBase} mr-3.75 w-80 py-3 text-center align-middle font-mono text-5xl/snug transition-colors duration-500`}
          // On a touch kiosk the number pad replaces the system keyboard, so ask
          // for none: the input still takes focus, so a barcode scanner or a
          // physical keyboard types into it as usual. Otherwise member IDs are
          // all digits, so ask for the number keyboard should one ever appear.
          // `pattern` is what makes iOS Safari pick the numeric layout;
          // `type="number"` is avoided because it would drop leading zeros and
          // add spinner arrows.
          inputMode={touchInput ? "none" : "numeric"}
          pattern="[0-9]*"
          enterKeyHint="go"
          autoCapitalize="off"
          autoCorrect="off"
          spellCheck={false}
          onBlur={scheduleRefocus}
          // A tap on the field is the obvious way in on a touch kiosk, so it
          // opens the pad just as the button beside it does.
          onClick={
            touchInput
              ? () => {
                  setPadOpen(true);
                }
              : undefined
          }
          onFocus={() => {
            clearRefocusTimeout();
          }}
          onChange={() => {
            syncMemberIdText();
            scheduleInputClearTimeout();
          }}
        />
        {/* With nothing typed there is nothing to submit, so the button offers
            the pad instead — which is the only way in on a kiosk with no
            keyboard and no scanner. It turns back into Submit as soon as there
            is an ID, whether that came from the pad, a keyboard or a scan. */}
        {showPadButton ? (
          <Button
            variant="kiosk"
            size="bare"
            type="button"
            className="inline-flex h-16 w-17.5 items-center justify-center"
            aria-label="Number pad"
            onClick={() => {
              setPadOpen(true);
            }}
          >
            <svg
              aria-hidden="true"
              viewBox="0 0 24 24"
              fill="currentColor"
              className="size-8"
            >
              <circle cx="6" cy="6" r="1.9" />
              <circle cx="12" cy="6" r="1.9" />
              <circle cx="18" cy="6" r="1.9" />
              <circle cx="6" cy="12" r="1.9" />
              <circle cx="12" cy="12" r="1.9" />
              <circle cx="18" cy="12" r="1.9" />
              <circle cx="6" cy="18" r="1.9" />
              <circle cx="12" cy="18" r="1.9" />
              <circle cx="18" cy="18" r="1.9" />
            </svg>
          </Button>
        ) : (
          <Button
            variant="kiosk"
            size="bare"
            type="submit"
            className="inline-flex h-16 w-17.5 items-center justify-center"
            disabled={submitDisabled}
            aria-label="Submit"
          >
            <svg
              aria-hidden="true"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth={3}
              strokeLinecap="round"
              strokeLinejoin="round"
              className="size-8"
            >
              <path d="M9 5l7 7-7 7" />
            </svg>
          </Button>
        )}
      </form>

      {padOpen && (
        <ScanNumberPadDialog
          value={memberIdText}
          onDigit={handleNumberPadDigit}
          onDelete={handleNumberPadDelete}
          onSubmit={handleNumberPadSubmit}
          onClose={() => {
            setPadOpen(false);
            scheduleRefocus();
          }}
          submitDisabled={submitDisabled || memberIdText === ""}
        />
      )}

      {((guestsEnabled && onOpenGuestDialog) ||
        (statusEnabled && onOpenStatusDialog)) && (
        <div className="mt-6 flex flex-wrap justify-center gap-3">
          {guestsEnabled && onOpenGuestDialog && (
            <Button variant="kiosk" type="button" onClick={onOpenGuestDialog}>
              Guest sign in / out
            </Button>
          )}
          {statusEnabled && onOpenStatusDialog && (
            <Button variant="kiosk" type="button" onClick={onOpenStatusDialog}>
              Who's here
            </Button>
          )}
        </div>
      )}

      <TransactionList
        transactionState={props.transactionState}
        large={largeMessages}
      />
    </>
  );

  if (!signedInInline) {
    return <div {...scanViewProps(screenPosition)}>{mainColumn}</div>;
  }

  // The panel sits beside the input rather than the input's usual centred
  // column growing to fill the screen, so a wide kiosk doesn't stretch the
  // member ID field across it — the field's width is fixed either way. The
  // row itself is left uncapped (no max-w/mx-auto) and cancels scanView's
  // shared px-2.5 with -mx-2.5, so the panel reaches the screen's true right
  // edge instead of leaving a gap there; the main column's own px-2.5 puts
  // that inset back on both sides, since there's no gap left to separate it
  // from the divider.
  return (
    <div {...scanViewProps(screenPosition, "inset-y-0")}>
      <div className="-mx-2.5 flex h-full">
        <div className="min-w-0 flex-7 px-2.5">{mainColumn}</div>
        <div
          className={`min-w-0 flex-3 border-l-[4.5px] p-4 ${nonProdDb ? "border-danger-env" : "border-brand"}`}
        >
          <ScanSignedInPanel
            onSignOut={onSignOutFromList}
            signOutDisabled={signOutFromListDisabled}
          />
        </div>
      </div>
    </div>
  );
}
