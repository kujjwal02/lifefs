# lifefs-diarize

Local speaker diarization for one audio stem: pyannote segmentation 3.0 and CAM++ voice vectors,
both through the `sherpa-onnx` crate. Lifted from mrec's `diarize` crate.

## API

- `Pyannote::load(models)` loads the two model files that `PyannoteModels` names, with the
  embedding model name stored on each vector. It makes no network call.
- `Pyannote::separate(stem)` reads a 16 kHz mono 16-bit PCM WAV of at most two hours. It returns
  the speaker turns and one 512-number unit vector for each speaker.
- Turn times are milliseconds from the start of the stem. Speaker numbers follow first appearance.
- A speaker with no clean turn of 1.5 s gets turns and no vector. A clean turn overlaps no other
  speaker.
- A vector is the duration-weighted mean of the speaker's three longest clean turns, 8 s each at
  most.
- Both calls block. Run them on a dedicated thread, never on the async reactor.
- One `separate` call cannot be interrupted: the safe Rust API has only the whole-file call.

## Model files

The caller names the files. The desktop job host takes them from the pinned catalogue of
`lifefs-stt-local`, which installs them here:

| Path below the models folder | SHA256 |
|---|---|
| `pyannote-segmentation-3-0/model.onnx` | `220ad67ca923bef2fa91f2390c786097bf305bceb5e261d4af67b38e938e1079` |
| `3dspeaker-campplus-en/3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx` | `357a834f702b80161e5b981182c038e18553c1f2ca752ed6cec2052365d4129b` |

Sources: the `speaker-segmentation-models` and `speaker-recongition-models` releases of
`k2-fsa/sherpa-onnx`. The job host names the embedding model `3dspeaker-campplus-en`, its
catalogue id.

## Clustering threshold

The cosine-distance cutoff is 0.60. mrec measured it on a 33.6 s two-voice synthetic fixture:
cutoffs 0.10 to 0.55 gave 3 to 6 clusters, and 0.60 to 0.75 gave the correct 2. 0.60 is the
smallest cutoff with no phantom cluster, so it merges the least. On that fixture the largest turn
boundary error was 78 ms and the run took about 0.09 of the audio's duration on an Apple M2.

Known failures on other synthetic voice pairs: two similar voices collapsed into one speaker, and
long repeated phrases switched labels inside a phrase. These fixtures do not calibrate real calls.

## Limits

- The crate checks that a model path is absolute, UTF-8 and an existing file. It does not check
  the hash.
- The native library can crash the process on a bad model. Load only checksum-verified models.
- The native clustering can use memory quadratic in the stem length.
- The `sherpa-onnx-sys` build script downloads its prebuilt native library at build time.
- The crate logs nothing and stores nothing.
