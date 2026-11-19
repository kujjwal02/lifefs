// Which WebCodecs encoder records the tab: HEVC when the machine has one, else H.264. Also the
// byte helpers the offscreen document shares.
import type { FragmentCodec } from "../gen/FragmentCodec";

export const FRAME_RATE = 15;
const BASE64_SLICE_BYTES = 32 * 1024;

interface EncoderCandidate {
  readonly codec: FragmentCodec;
  readonly codecString: string;
  readonly bitrateBps: number;
}

const ENCODER_CANDIDATES: readonly EncoderCandidate[] = [
  { codec: "hevc", codecString: "hvc1.1.6.L93.B0", bitrateBps: 700_000 },
  { codec: "h264", codecString: "avc1.64001f", bitrateBps: 1_000_000 },
  { codec: "h264", codecString: "avc1.4d401f", bitrateBps: 1_000_000 },
];
const ACCELERATIONS: readonly HardwareAcceleration[] = ["prefer-hardware", "no-preference"];

export interface ChosenEncoder {
  readonly codec: FragmentCodec;
  readonly config: VideoEncoderConfig;
}

// The sample entry needs the length-prefixed stream, not Annex B, so each codec asks for it.
function formatOption(codec: FragmentCodec): Partial<VideoEncoderConfig> {
  switch (codec) {
    case "hevc":
      // lib.dom has no `hevc` key yet; Chrome reads it.
      return { hevc: { format: "hevc" } } as Partial<VideoEncoderConfig>;
    case "h264":
      return { avc: { format: "avc" } };
  }
}

export async function pickEncoder(
  widthPx: number,
  heightPx: number,
): Promise<ChosenEncoder | undefined> {
  for (const candidate of ENCODER_CANDIDATES) {
    for (const hardwareAcceleration of ACCELERATIONS) {
      const config: VideoEncoderConfig = {
        codec: candidate.codecString,
        width: widthPx,
        height: heightPx,
        bitrate: candidate.bitrateBps,
        framerate: FRAME_RATE,
        latencyMode: "realtime",
        bitrateMode: "variable",
        hardwareAcceleration,
        ...formatOption(candidate.codec),
      };
      const support = await VideoEncoder.isConfigSupported(config).catch(() => undefined);
      if (support?.supported === true) return { codec: candidate.codec, config };
    }
  }
  return undefined;
}

export function base64Of(bytes: Uint8Array): string {
  let binary = "";
  for (let offset = 0; offset < bytes.length; offset += BASE64_SLICE_BYTES) {
    binary += String.fromCharCode(...bytes.subarray(offset, offset + BASE64_SLICE_BYTES));
  }
  return btoa(binary);
}

export function copyOf(bufferSource: AllowSharedBufferSource): Uint8Array {
  if (ArrayBuffer.isView(bufferSource)) {
    return new Uint8Array(
      bufferSource.buffer.slice(
        bufferSource.byteOffset,
        bufferSource.byteOffset + bufferSource.byteLength,
      ),
    );
  }
  return new Uint8Array(bufferSource.slice(0));
}

export function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}
