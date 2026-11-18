/* global __SPEECH_PARTS__ */
// Injected into the bot's Meet tab before any page script runs. __SPEECH_PARTS__ is replaced with
// a JSON array of base64 WAV files. The microphone is silent until speak(i) plays part i once.
(() => {
  const parts = __SPEECH_PARTS__;
  const context = new AudioContext();
  const destination = context.createMediaStreamDestination();
  const devices = navigator.mediaDevices;
  const toBuffer = (base64) => {
    const bytes = Uint8Array.from(atob(base64), (c) => c.charCodeAt(0));
    return context.decodeAudioData(bytes.buffer);
  };
  window.__lifefsSpeak = async (index) => {
    await context.resume();
    const source = context.createBufferSource();
    source.buffer = await toBuffer(parts[index]);
    source.connect(destination);
    source.start();
    return Math.round(source.buffer.duration * 1000);
  };
  devices.getUserMedia = (constraints) => {
    const tracks = [];
    if (constraints?.audio) tracks.push(destination.stream.getAudioTracks()[0]);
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
