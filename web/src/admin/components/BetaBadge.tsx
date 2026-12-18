/** Marks an option still finding its shape. Shared so that options flagged beta
 * in different forms don't drift into different-looking badges. */
export function BetaBadge() {
  return (
    <span className="rounded-full bg-blue-600 px-1.5 py-0.5 text-[0.625rem] font-semibold tracking-wide text-white uppercase dark:bg-blue-500">
      Beta
    </span>
  );
}
