# Install instructions for AI agents

You are an AI agent that installs gemini-dictate on the user's Mac.
Do the steps in order. Do not skip a check. Stop and tell the user if a step fails twice.

Steps marked **USER** need the user. You cannot do them. Ask the user, then wait.

## Facts

| Item | Value |
|---|---|
| Platform | macOS 11 or later, Apple Silicon or Intel |
| App | `~/Applications/GeminiDictate.app` |
| Login agent | `~/Library/LaunchAgents/com.fc.gemini-dictate.plist`, label `com.fc.gemini-dictate` |
| Log | `~/Library/Logs/gemini-dictate.log` |
| API key file | `~/.gemini_key` |
| Default hotkey | Globe (fn) key |

## Step 1. Check the platform

```sh
uname -s    # must print Darwin
```

If it does not print `Darwin`, stop. The app works only on macOS.

## Step 2. Get the API key (USER)

```sh
test -s ~/.gemini_key && echo "key found" || echo "key missing"
```

If the key is missing, ask the user for a Gemini API key. They get one at
https://aistudio.google.com/apikey. Never invent a key. Then save it:

```sh
printf '%s\n' "THE_KEY" > ~/.gemini_key && chmod 600 ~/.gemini_key
```

Do not print the key, and do not write it to any other file.

## Step 3. Get the repository

```sh
gh repo clone KyaniteHQ/gemini-dictate && cd gemini-dictate
```

Skip this step if you are already in the repository.

## Step 4. Install the app

Use path A if `cargo --version` works. Use path B if it does not.

### Path A: build from source

```sh
security find-identity -v -p codesigning | grep -c "Developer ID Application"
```

- If this prints `1` or more: run `./install.sh`
- If this prints `0`: run `SIGN_ID=- ./install.sh`

`SIGN_ID=-` makes an ad-hoc signature. With it, macOS forgets the permissions of step 6
after each rebuild, and the user must grant them again.

### Path B: install a release, no Rust needed

```sh
T=$(mktemp -d)
gh release download --repo KyaniteHQ/gemini-dictate --pattern '*.zip' --dir "$T"
unzip -q "$T"/*.zip -d "$T"
PREBUILT_APP="$T/GeminiDictate.app" ./install.sh
rm -rf "$T"
```

Both paths must end with the line `started. Log: ...`. The app now runs, and it starts at every login.

## Step 5. Turn off the built-in dictation on the Globe key

```sh
defaults read com.apple.HIToolbox AppleFnUsageType    # tell the user this old value
defaults write com.apple.HIToolbox AppleFnUsageType -int 0
```

`0` means "Do Nothing". To undo, write the old value back.
If the built-in dictation still opens later, ask the user to set
System Settings > Keyboard > "Press 🌐 key to" to "Do Nothing".

Skip this step if the user wants another hotkey. See "Options".

## Step 6. Grant the permissions (USER)

The app shows up to three macOS prompts. Ask the user to do this:

1. Click **Allow** on the microphone prompt from GeminiDictate.
2. Open System Settings > Privacy & Security > **Input Monitoring** and turn on GeminiDictate.
3. Open System Settings > Privacy & Security > **Accessibility** and turn on GeminiDictate.

Wait until the user says this is done. Then restart the app, because macOS applies
Input Monitoring only to a newly started app:

```sh
launchctl kickstart -k "gui/$(id -u)/com.fc.gemini-dictate"
```

## Step 7. Verify

```sh
sleep 3; tail -3 ~/Library/Logs/gemini-dictate.log
```

The last lines must be:

```
permissions: Input Monitoring granted, Accessibility granted
ready
```

If a permission says `MISSING`, go back to step 6 for that permission.
If `ready` is absent, the app is waiting for the microphone prompt or for Input Monitoring.

## Step 8. Test (USER)

Ask the user to click into a text field, hold the Globe key, say one sentence, and release.
Then read the log:

```sh
tail -3 ~/Library/Logs/gemini-dictate.log
```

| Log shows | Meaning | Action |
|---|---|---|
| `listening...` then `<N> ms after release, <N> characters` | It works. | Done. |
| No `listening...` line | Key events do not arrive. | Run the restart command of step 6. Check Input Monitoring. |
| `no speech heard` every time | The app hears silence. | Ask the user to turn on GeminiDictate in Privacy & Security > Microphone. |
| `<N> ms after release` but no text appears | The app cannot type. | Ask the user to turn on GeminiDictate in Privacy & Security > Accessibility. |
| `error: ...` with `API key not valid` | The key is wrong. | Go back to step 2. |
| `cancelled` | The hold was shorter than 0.3 s, or another key was pressed. | Ask the user to hold the key longer. |

The log stores timings and character counts. It never stores the spoken words.

## Options

The login agent runs the app with no arguments. To change an option, add the arguments to
`ProgramArguments` in the login agent file, then run the restart command of step 6.

| Argument | Effect |
|---|---|
| `--key right_option` | Other hotkey. Also `right_cmd`, `right_ctrl`, `f5`. |
| `--mode VERBATIM` | Keep filler words. The default `SMART` removes them. |
| `--no-live` | Type only the final text, on release. |

`./install.sh` writes the login agent file again and removes these arguments.

## Uninstall

```sh
./install.sh uninstall
```

This stops the app and removes the app and the login agent. It keeps `~/.gemini_key` and the log.
To restore the built-in dictation, write the old value of step 5 back.
