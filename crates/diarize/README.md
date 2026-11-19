# mrec-diarize

Blocking offline pyannote segmentation 3.0 + English 3D-Speaker CAM++ diarization through the
**official `sherpa-onnx` 2.0.1 Rust crate**, plus single-clip embeddings. Models are passed as
absolute paths; this crate never downloads them. W3 owns checksummed installation. This crate
knows neither people nor the RPC transport and does not depend on sibling leaf crates.

## API

- `Diarizer::load(segmentation_path, embedding_path, threads)` loads local files (1..=8 CPU threads,
  2 used in measurements). One mutable owner serializes inference.
- `diarize(&[f32], Options, &AtomicBool, FnMut(Progress)) -> Diarization`: 16 kHz mono, finite
  samples in [-1,1], at most **two hours**. `Clustering::Threshold(0.60)` is the default cosine
  **distance** cutoff (higher merges more); `KnownSpeakers(1..=64)` bypasses threshold.
  Returns chronological `Turn {start_ms,end_ms,speaker}`, canonical zero-based speaker indices
  ordered by first appearance, and `DiarizedSpeaker {index,embedding,speech_ms}`. Native timing and
  counts are validated; same-speaker overlaps count once for duration; real overlap stays intact.
- Centroids: duration-weighted average of normalized embeddings from at most three longest clean
  turns, each capped to its final 8 s; exclude turns overlapping another speaker. A tiny cluster
  with no clean >=1.5 s turn retains turns but has an **empty embedding**. Never enroll that vector.
  CAM++ here emits 512 dimensions, not a hard-coded assumption in production. Embeddings have no
  `Debug` implementation. Failed native operations are typed errors, never partial success.
- `Embedder::load` / `embed(&[f32], &AtomicBool) -> Vec<f32>`: a clean single-speaker clip of
  1.5..=8 seconds. Longer clips are rejected, not silently truncated. Unit-normalized result.
- `voices(&mut Embedder, samples, turns, cancelled, progress)` computes the same clean-turn
  centroids for labels supplied by another local diarizer. The same two-hour waveform bound
  applies; no usable clean interval produces an empty, non-enrollable embedding.

Run on a dedicated inference thread in `mrec-transcriber`, NOT the async reactor. The safe Rust
2.0.1 diarization API exposes only whole-file `process`, not the C progress callback. Progress is
honest stage boundaries (`Clustering`, `Embeddings`, `Complete`). Cooperative cancellation is
checked before/after native work and each centroid; no partial result is returned. **To cancel
immediately during the native call, the engine must kill/restart its owned worker process**, as
architecture §5 specifies. Neither dropping a future nor this atomic flag interrupts native code.

## Tests and reproduction (silent; no permissions or windows)

Normal tests never read models, synthesize speech, touch the microphone or use the network:

```sh
just cargo test -p mrec-diarize
```

For the opt-in live gate, preinstall the two files under `$MREC_DEV_MODELS` (default
`~/.t3/mrec-dev-models`), then:

```sh
export MREC_SYNTHETIC_SECOND_VOICE=Fred
export MREC_SYNTHETIC_FIXTURE="$(python3 crates/diarize/tests/make_synthetic.py)"
just cargo test -p mrec-diarize --test live_synthetic -- --ignored --nocapture --test-threads=1
# The printed fixture directory is private temporary data; remove when finished:
rm -r "$MREC_SYNTHETIC_FIXTURE"
```

The committed generator runs `/usr/bin/say` to AIFF and `/usr/bin/afconvert` to 16 kHz PCM WAV,
**never playback**. Four distinct synthetic phrases, alternating Samantha/Fred, 155 words/minute,
one-second gaps; truth spans are measured from synthesized samples above amplitude 200/32768,
with 20 ms padding. The test asserts two distinct recurring voices, >90% per-phrase coverage,
outer turn boundaries within 500 ms, normalized 512-d embeddings, silence and cancellation.
A phrase can contain an internal silence (Fred has a 540 ms pause); native VAD may split it, so
truth compares the union of that voice's speech within each phrase, not an artificial requirement
that speech contain no silence. Both automatic threshold and known-count paths are tested.

## Measurements on this Apple M2

sherpa native 2.0.1 (`af2d8d81`), CPU provider, 2 threads, developer build, no audio playback.
Numbers vary under the other parallel builders' load; these are measured, not benchmarks promised
for arbitrary meetings.

**Primary 33.606 s Samantha/Fred fixture**: truth vs inferred envelopes (known count):

| Voice | Truth ms | Found ms | Maximum boundary error |
|---|---|---|---|
| Samantha | 1000–7634 | 993–7608 | 26 ms |
| Fred | 8634–16381 | 8587–16400 | 47 ms |
| Samantha | 17381–23936 | 17328–23858 | 78 ms |
| Fred | 24936–32606 | 24938–32583 | 23 ms |

Final serial live run: loading **0.351 s**, automatic **3.032 s / RTF 0.0902**, known count
**2.835 s / RTF 0.0844**. Inference plus centroids typically **2.7–3.6 s**, RTF **0.081–0.107** (one
busy run 3.94 s / 0.117). Default threshold 0.60 maximum envelope error 78 ms too (third start
17345 instead of 17328). At distance 0.10: 6 clusters; 0.15/0.20: 5; 0.25: 3; 0.30: 4;
0.35/0.40/0.55: 3; **0.60/0.65/0.70/0.75: 2**. Chose **0.60**, the smallest measured cutoff
without phantom clusters on the primary fixture, to limit needless merging. Unlike the upstream
policy, no duration ramp or phantom-cluster deletion silently erases minority participants.

CAM++ whole-clip cosine calibration (different phrases, <=8 s, unit vectors):

| Fixture | Same voice | Different voice |
|---|---|---|
| Samantha/Fred (primary) | 0.916515–0.940697 | 0.118379–0.181317 |
| Samantha/Daniel (~31.8 s) | 0.920563–0.939625 | 0.727726–0.789956 |
| Samantha/Alex (~33.1 s) | 0.823524–0.948048 | 0.258925–0.598894 |
| Samantha/Daniel (repeated phrases, ~59.5 s) | 0.927415–0.935561 | 0.091089–0.119718 |

The user-selected speaker-identity suggestion cutoff is now **0.65**, with margin **0.08** (in
`mrec-speakers`); it is distinct from diarization's clustering distance. Unlike the former 0.85
policy, it admits Alex's weaker same-voice observation **and** the short Daniel impostor scores.
The margin rejects near ties between enrolled people, not unknown impostors with a single profile.
Scores below the engine's separate **0.95** automatic-display cutoff remain suggestions; matching
never confirms identity or enrolls a voice. These few synthetic voices do NOT calibrate real-world
accuracy, and the lower cutoff increases false-match risk.

**Known failures retained in the report:** short Samantha/Daniel collapsed at 0.55 and fragmented
at lower cutoffs; even known count 2 produced one *audible* label (the second cluster did not win
frames). Long repeated Daniel phrases also suffered within-phrase label switches. Alex likewise
fragmented. Changing to Fred is explicitly a second fixture, not hiding a failed Daniel check.
Reproduce with `MREC_SYNTHETIC_SECOND_VOICE=Daniel` (or Alex), regenerate and run the same test;
expect the strict diarization gate to fail. `MREC_SYNTHETIC_LONG=1` repeats each phrase. No claimed
500 ms guarantee exists outside the passing fixture. Real calls, noise, overlap and long-meeting
clustering need wave-2 evaluation; allow explicit known speaker counts and retain uncertain labels.

## Models used (shared cache only)

Official assets referenced by the read-only upstream registry:

- https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-segmentation-models/sherpa-onnx-pyannote-segmentation-3-0.tar.bz2
  (6,958,444 bytes, SHA256 `24615ee884c897d9d2ba09bb4d30da6bb1b15e685065962db5b02e76e4996488`)
- extracted `sherpa-onnx-pyannote-segmentation-3-0/model.onnx`: 5,992,913 bytes,
  SHA256 `220ad67ca923bef2fa91f2390c786097bf305bceb5e261d4af67b38e938e1079`
- https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-recongition-models/3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx
  (29,596,978 bytes, SHA256 `357a834f702b80161e5b981182c038e18553c1f2ca752ed6cec2052365d4129b`)

Only these speech models were downloaded; temporary-name + size-check + rename, cached files reused.
W3 should pin the above digests in its catalogue. Rust sherpa's own build script separately obtains
its native library archive; distribution must audit/package that artifact, not download at runtime.

## Security and known limits

No code reads arbitrary recording files; caller supplies bounded samples. Absolute model paths
must be verified/owned by the engine's model service (this crate checks UTF-8/NUL/existence, not
root containment or hash). Invalid sample rates cannot be inferred from a slice: caller resamples.
Models/native inference can crash or terminate the process: use only checksum-verified models and
worker isolation/timeouts. Native diagnostics are not captured here; debug is disabled. This crate
logs nothing and stores no voiceprints. No custom unsafe code. Native `process` may allocate
quadratic clustering memory on long inputs; the two-hour public bound is not a low-memory guarantee.
Wave 2 should impose a job memory budget/worker timeout and evaluate long-file handling before use.

Official API consulted:
https://github.com/k2-fsa/sherpa-onnx/blob/master/rust-api-examples/examples/offline_speaker_diarization.rs
and the installed 2.0.1 Rust sources; native policy checked in
https://github.com/k2-fsa/sherpa-onnx/blob/v2.0.1/sherpa-onnx/csrc/fast-clustering.cc .
