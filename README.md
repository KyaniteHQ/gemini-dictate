<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/banner-dark.png">
  <img alt="gemini-dictate by KyaniteLabs. Hold a key, speak, and it types." src=".github/banner-light.png">
</picture>

# gemini-dictate

Push-to-talk dictation for macOS with Gemini Transcribe Live (`gemini-transcribe-live-1`).
It replaces the built-in dictation on the Globe key.

| Gesture | Result |
|---|---|
| Hold Globe, speak, release | Text is typed at the cursor while you speak. On release it is corrected to the final transcript. |
| Press Globe twice | Hands-free dictation. Press Globe once more to finish. |
| Globe + another key | Cancels and erases the typed text, so Globe shortcuts still work. |

## Install

1. Get a Gemini API key from [Google AI Studio](https://aistudio.google.com/apikey).
2. Save it: `echo YOUR_KEY > ~/.gemini_key && chmod 600 ~/.gemini_key`
3. Run `./install.sh`. This needs Rust and a code-signing identity (`SIGN_ID=- ./install.sh` for an ad-hoc signature).
4. Allow the three permissions for GeminiDictate: Microphone, Input Monitoring, Accessibility.
5. Set System Settings > Keyboard > "Press 🌐 key to" to "Do Nothing".

The installer puts `GeminiDictate.app` in `~/Applications` and starts it at every login.
If the key does nothing after you grant Input Monitoring, run `./install.sh` again to restart the app.

`./install.sh uninstall` stops and removes it. The log is `~/Library/Logs/gemini-dictate.log`.
It stores timings and character counts, not your words.

## Options

Run the binary by hand to try other settings:

```
gemini-dictate --key right_option   # or right_cmd, right_ctrl, f5
gemini-dictate --mode VERBATIM      # keep filler words
gemini-dictate --no-live            # type only the final text
gemini-dictate --file clip.pcm      # transcribe a 16 kHz s16le mono PCM file and print
```

## Notes

- Smart mode removes filler words and resolves self-corrections. It also invents text when it hears
  no speech, so the app ignores a final transcript that has no partial transcript before it.
- A session ends after 9.5 minutes, because the API closes it at 10 minutes.
- `dictate.py` and `bench.py` are the original Python prototype and a timing tool.
