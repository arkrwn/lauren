# Experimental speech

Speech is disabled unless the local operator configures it for a profile.
Lauren sends only the audio or text supplied to an explicit `voice` command.
Chat messages cannot start audio capture, read local files, or call speech
endpoints. The speech backend uses OpenAI-compatible audio endpoints and is
configured independently from the text model.

```toml
[profiles.personal.speech]
base_url = "https://speech.example.com/v1"
api_key_env = "LAUREN_SPEECH_KEY"
stt_model = "transcription-model"
tts_model = "speech-model"
voice = "voice-id"
```

Store `LAUREN_SPEECH_KEY` in the profile vault or provide it through the
profile's existing environment credential mode. Use a trusted endpoint.
A key is optional for loopback HTTP. Choose model and voice IDs supported by
the endpoint.

```sh
lauren voice personal transcribe recording.wav
printf '%s\n' 'Hello' | lauren voice personal speak greeting.wav
lauren voice personal talk recording.wav reply.wav
```

`transcribe` prints the text of an existing WAV file. `speak` reads text from
stdin and writes a new WAV file. `talk` transcribes one recording, applies
the profile's model veto and skills, generates a stateless text reply, and
writes its audio. The output file must be new. Audio is limited to 16 MiB
and text to 16 KiB.

## Live Talk

With SoX's `rec` and `play` available on your Mac or Linux machine, run
`lauren voice personal live` from an interactive terminal. On macOS, allow the
terminal to access the microphone when prompted. Press Enter to record a
five-second clip. Lauren transcribes it, generates a reply, and plays the
synthesized WAV before waiting for the next turn. Type `q` to quit.
A clip and its reply are stored in a private temporary directory and removed
when the turn finishes.

Live Talk uses fixed-duration, turn-based recording. The loopback test uses
simulated audio devices. Check recording and playback on your own hardware
before relying on it.
