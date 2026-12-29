import { useEffect, useState } from "react";
import { formatClock } from "../lib/clockFormat";

export default function KioskClock({
  format,
  className,
}: {
  format: string;
  className?: string;
}) {
  const [now, setNow] = useState(() => new Date());
  useEffect(() => {
    const id = window.setInterval(() => setNow(new Date()), 1000);
    return () => window.clearInterval(id);
  }, []);
  return (
    <time dateTime={now.toISOString()} className={className}>
      {formatClock(now, format)}
    </time>
  );
}
