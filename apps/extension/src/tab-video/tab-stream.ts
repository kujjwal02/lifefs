// Opens the Meet tab's stream from the worker's stream id and plays its audio back, since tab
// capture mutes the tab for the user.
import { EMPTY, held, type Slot } from "./capture-state";
import { FRAME_RATE } from "./encoder-pick";

const FRAME_WIDTH_PX = 1280;
const FRAME_HEIGHT_PX = 720;

function openTabStream(streamId: string): Promise<MediaStream> {
  const source: ChromeTabCaptureConstraints = {
    chromeMediaSource: "tab",
    chromeMediaSourceId: streamId,
  };
  const constraints: MediaStreamConstraints = {
    audio: { mandatory: source },
    video: {
      mandatory: {
        ...source,
        // Equal bounds make Chrome letterbox into one size, so a window resize keeps the part.
        minWidth: FRAME_WIDTH_PX,
        maxWidth: FRAME_WIDTH_PX,
        minHeight: FRAME_HEIGHT_PX,
        maxHeight: FRAME_HEIGHT_PX,
        maxFrameRate: FRAME_RATE,
      },
    },
  };
  return navigator.mediaDevices.getUserMedia(constraints);
}

async function playBack(stream: MediaStream): Promise<Slot<AudioContext>> {
  if (stream.getAudioTracks().length === 0) return EMPTY;
  const context = new AudioContext({ latencyHint: "interactive" });
  context.createMediaStreamSource(stream).connect(context.destination);
  await context.resume();
  return held(context);
}

/** What the worker's start names: the tab's stream and the call its fragments belong to. */
export interface StartOrder {
  readonly streamId: string;
  readonly sessionId: string;
  readonly meetingCode: string;
  readonly captureId: string;
}

// The stream is released on any failure before the capture holds it, since nothing else would
// end its tracks until the document closes.
export async function openCapture(order: StartOrder): Promise<{
  readonly stream: MediaStream;
  readonly videoTrack: MediaStreamTrack;
  readonly playback: Slot<AudioContext>;
}> {
  const stream = await openTabStream(order.streamId);
  try {
    const [videoTrack] = stream.getVideoTracks();
    if (videoTrack === undefined) throw new Error("the tab stream has no video track");
    return { stream, videoTrack, playback: await playBack(stream) };
  } catch (error) {
    for (const track of stream.getTracks()) track.stop();
    throw error;
  }
}
