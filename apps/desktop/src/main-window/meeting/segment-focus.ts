// A request to show one transcript segment, from outside the transcript. It is a handle, not
// state, so a second citation of the same segment shows it again.

/** Scrolls one segment into view and flashes it. */
type ShowSegment = (seq: number) => void;

export interface SegmentFocus {
  /** Shows the segment with this `seq`, once the transcript is on screen. */
  readonly show: (seq: number) => void;
  /** The transcript registers how to show a segment; one transcript per meeting page. */
  readonly attach: (shower: ShowSegment) => () => void;
}

export function createSegmentFocus(): SegmentFocus {
  let shower: ShowSegment | null = null;
  return {
    show: (seq) => {
      shower?.(seq);
    },
    attach: (attached) => {
      shower = attached;
      return () => {
        if (shower === attached) shower = null;
      };
    },
  };
}
