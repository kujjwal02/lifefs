/* global __SPEECH_PARTS__ */
// Injected into the bot's Meet tab before any page script runs. __SPEECH_PARTS__ is replaced with
// a JSON array of base64 WAV files. The microphone is silent until speak(i) plays part i once.
(() => {
  const parts = __SPEECH_PARTS__;
  // The audio is made when the page first asks for the microphone, not here. On Meet an
  // AudioContext made at document start stays suspended, and `resume()` never settles, even in a
  // user gesture; one made after the page loads runs.
  let audio;
  const openAudio = () => {
    if (!audio) {
      const context = new AudioContext();
      audio = { context, destination: context.createMediaStreamDestination() };
    }
    return audio;
  };
  const devices = navigator.mediaDevices;
  const toBuffer = (context, base64) => {
    const bytes = Uint8Array.from(atob(base64), (c) => c.charCodeAt(0));
    return context.decodeAudioData(bytes.buffer);
  };
  window.__lifefsSpeak = async (index) => {
    const { context, destination } = openAudio();
    const isRunning = await Promise.race([
      context.resume().then(() => true),
      new Promise((done) => setTimeout(() => done(false), 3000)),
    ]);
    if (!isRunning) throw new Error(`the fake mic's audio is ${context.state}`);
    const source = context.createBufferSource();
    source.buffer = await toBuffer(context, parts[index]);
    source.connect(destination);
    source.start();
    return Math.round(source.buffer.duration * 1000);
  };
  devices.getUserMedia = (constraints) => {
    const tracks = [];
    if (constraints?.audio) tracks.push(openAudio().destination.stream.getAudioTracks()[0]);
    if (constraints?.video) {
      const canvas = document.createElement("canvas");
      canvas.width = 640;
      canvas.height = 360;
      const draw = canvas.getContext("2d");
      setInterval(() => {
        draw.fillStyle = "#246";
        draw.fillRect(0, 0, 640, 360);
      }, 500);
      tracks.push(canvas.captureStream(5).getVideoTracks()[0]);
    }
    return Promise.resolve(new MediaStream(tracks));
  };
  const device = (deviceId, kind, label) => ({
    deviceId,
    kind,
    label,
    groupId: "fake",
    toJSON() {
      return this;
    },
  });
  // Meet reads the permission state before it opens media; "prompt" makes it ask with a dialog.
  const realQuery = navigator.permissions.query.bind(navigator.permissions);
  navigator.permissions.query = (descriptor) =>
    descriptor?.name === "microphone" || descriptor?.name === "camera"
      ? Promise.resolve(
          // A PermissionStatus is an EventTarget: Meet listens on it for changes.
          Object.assign(new EventTarget(), {
            state: "granted",
            name: descriptor.name,
            onchange: null,
          }),
        )
      : realQuery(descriptor);
  devices.enumerateDevices = () =>
    Promise.resolve([
      device("fake-mic", "audioinput", "Test speech"),
      device("fake-cam", "videoinput", "Test camera"),
    ]);
  // The bot must not play call audio aloud.
  const play = HTMLMediaElement.prototype.play;
  HTMLMediaElement.prototype.play = function () {
    this.muted = true;
    return play.call(this);
  };
})();
