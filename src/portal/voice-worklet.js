// The worklet never plays microphone samples or makes network requests.
class LaurenMic extends AudioWorkletProcessor {
  constructor() {
    super();
    this.samples = new Float32Array(Math.round(sampleRate / 20));
    this.used = 0;
  }
  process(inputs) {
    const input = inputs[0]?.[0];
    if (!input) return true;
    for (const value of input) {
      this.samples[this.used++] = value;
      if (this.used === this.samples.length) {
        this.port.postMessage(this.samples,[this.samples.buffer]);
        this.samples = new Float32Array(Math.round(sampleRate / 20));
        this.used = 0;
      }
    }
    return true;
  }
}
registerProcessor("lauren-mic",LaurenMic);
