# lifefs-native-host

Chrome native messaging host for the lifefs Meet extension.

## Origin

Started from Anarlog's `crates/chrome-native-host`, through meeting-capture's `crates/native-host`
at `9ea7e3a`:

- Upstream: <https://github.com/fastrepl/anarlog>
- Commit: `6fd155aa1af39ef652b767133caccb280de750f6`
- Licence: MIT, copied in `LICENSE`.

Kept: the frame reader and writer with their length limits. Replaced: the relay to the app
socket, which is an outbox write here.
