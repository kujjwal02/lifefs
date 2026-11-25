// The call clock the transcript, citation chips and the now-playing pill all show.

/** A position as m:ss, or h:mm:ss past an hour, as the transcript shows its lines. */
export function clockOf(positionMs: number): string {
  const totalSeconds = Math.floor(positionMs / 1000);
  const seconds = String(totalSeconds % 60).padStart(2, "0");
  const minutes = Math.floor(totalSeconds / 60) % 60;
  const hours = Math.floor(totalSeconds / 3600);
  return hours === 0
    ? `${String(minutes)}:${seconds}`
    : `${String(hours)}:${String(minutes).padStart(2, "0")}:${seconds}`;
}
