// Chrome media APIs that the offscreen capture calls and lib.dom does not declare yet. These
// merge into the lib.dom globals, so call sites need no type assertions.

/** WebCodecs HEVC options. The sample entry needs the length-prefixed `hevc` format. */
interface HevcEncoderConfig {
  format?: "annexb" | "hevc";
}

interface VideoEncoderConfig {
  hevc?: HevcEncoderConfig;
}

/** Turns a video track into a stream of frames (Media Capture Transform). */
interface MediaStreamTrackProcessor {
  readonly readable: ReadableStream<VideoFrame>;
}

declare const MediaStreamTrackProcessor: {
  prototype: MediaStreamTrackProcessor;
  new (init: { track: MediaStreamTrack }): MediaStreamTrackProcessor;
};

/** Chrome's legacy constraints, the only form its tab capture reads. */
interface ChromeTabCaptureConstraints {
  chromeMediaSource: "tab";
  chromeMediaSourceId: string;
  minWidth?: number;
  maxWidth?: number;
  minHeight?: number;
  maxHeight?: number;
  maxFrameRate?: number;
}

interface MediaTrackConstraints {
  mandatory?: ChromeTabCaptureConstraints;
}
