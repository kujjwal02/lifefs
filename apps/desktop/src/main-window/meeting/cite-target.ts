// The note pane and the transcript share this one shape, so a citation needs neither module.
export interface CiteTarget {
  readonly seq: number;
  readonly startMs: number;
}
