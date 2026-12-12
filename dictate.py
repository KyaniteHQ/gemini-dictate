"""Push-to-talk dictation with Gemini Transcribe Live.

Hold the hotkey and speak. The text is typed at the cursor while you speak.
Release the key to finish. The text is then corrected to the final transcript.
Press the hotkey twice to dictate hands-free. Press it once more to finish.

  dictate.py                      Globe (fn) key, Smart mode
  dictate.py --key right_option   use another key
  dictate.py --no-live            type only the final text
  dictate.py --mode VERBATIM      keep filler words
  dictate.py --file clip.pcm      no mic, no typing: stream a 16 kHz PCM file and print

The API key is read from GEMINI_API_KEY or ~/.gemini_key.
"""
import argparse
import asyncio
import base64
import json
import os
import sys
import time

import websockets

MODEL = "gemini-transcribe-live-1"
RATE = 16000
BLOCK = RATE // 10  # 100 ms of frames
URL = (
    "wss://generativelanguage.googleapis.com/ws/"
    "google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent"
)
END = object()
MIN_HOLD_S = 0.3
DOUBLE_PRESS_S = 0.5  # max gap between a short press and the next press
MAX_SESSION_S = 570  # the API closes a session after 10 minutes
GLOBE_VK = 63
FINAL_TIMEOUT_S = 5


def load_key():
    key = os.environ.get("GEMINI_API_KEY")
    if not key:
        key = open(os.path.expanduser("~/.gemini_key")).read().strip()
    return key


class Session:
    """One hold of the hotkey: audio chunks in, one final text out."""

    def __init__(self):
        self.chunks = asyncio.Queue()
        self.pressed_at = time.perf_counter()
        self.released_at = None
        self.cancelled = False


async def transcribe(session, key, mode, on_interim=None):
    """Return (text, ms from key release to final text).

    on_interim is called with each partial transcript while the user speaks.
    """
    async with websockets.connect(URL + "?key=" + key, max_size=None) as ws:
        await ws.send(json.dumps({"setup": {
            "model": "models/" + MODEL,
            "generationConfig": {"responseModalities": ["TEXT"]},
            "realtimeInputConfig": {"automaticActivityDetection": {"disabled": True}},
            "inputAudioTranscription": {"mode": mode},
        }}))
        reply = json.loads(await ws.recv())
        if "setupComplete" not in reply:
            raise RuntimeError(f"setup failed: {reply}")
        await ws.send(json.dumps({"realtimeInput": {"activityStart": {}}}))

        async def pump():
            # Audio recorded while the socket was connecting is already queued.
            # It is sent in a burst, then the queue drains at real-time speed.
            while True:
                chunk = await session.chunks.get()
                if chunk is END:
                    await ws.send(json.dumps({"realtimeInput": {"activityEnd": {}}}))
                    return
                await ws.send(json.dumps({"realtimeInput": {"audio": {
                    "data": base64.b64encode(chunk).decode(),
                    "mimeType": f"audio/pcm;rate={RATE}"}}}))

        pump_task = asyncio.create_task(pump())
        finals, interim = [], ""
        try:
            while True:
                timeout = FINAL_TIMEOUT_S if pump_task.done() else None
                try:
                    msg = json.loads(await asyncio.wait_for(ws.recv(), timeout))
                except asyncio.TimeoutError:
                    break  # no final arrived: fall back to the last interim
                content = msg.get("serverContent", {})
                if "interimInputTranscription" in content:
                    interim = content["interimInputTranscription"].get("text", "")
                    if on_interim and not finals:
                        on_interim(interim)
                if "inputTranscription" in content:
                    finals.append(content["inputTranscription"].get("text", ""))
                if content.get("generationComplete") or content.get("turnComplete"):
                    break
        finally:
            pump_task.cancel()
        text = "".join(finals).strip() or interim.strip()
        delay_ms = (time.perf_counter() - session.released_at) * 1000
        return text, delay_ms


async def run_file(path, key, mode):
    """Feed a PCM file as a microphone would: audio starts before the socket is up."""
    pcm = open(path, "rb").read()
    session = Session()

    async def feed():
        for i in range(0, len(pcm), BLOCK * 2):
            session.chunks.put_nowait(pcm[i:i + BLOCK * 2])
            await asyncio.sleep(0.1)
        session.released_at = time.perf_counter()
        session.chunks.put_nowait(END)

    feeder = asyncio.create_task(feed())
    text, delay_ms = await transcribe(session, key, mode)
    await feeder
    print(f"{delay_ms:.0f} ms after release: {text}")


async def run_hotkey(hold_key_name, key, mode, live):
    import sounddevice as sd
    from pynput import keyboard

    import Quartz

    class Listener(keyboard.Listener):
        """pynput reports the Globe key as released on every event. Read its flag here."""

        def _handle_message(self, proxy, event_type, event, refcon, injected):
            vk = Quartz.CGEventGetIntegerValueField(event, Quartz.kCGKeyboardEventKeycode)
            if event_type == Quartz.kCGEventFlagsChanged and vk == GLOBE_VK:
                down = Quartz.CGEventGetFlags(event) & Quartz.kCGEventFlagMaskSecondaryFn
                (self.on_press if down else self.on_release)(globe, injected)
            else:
                super()._handle_message(proxy, event_type, event, refcon, injected)

    globe = keyboard.KeyCode.from_vk(GLOBE_VK)
    hold_keys = {
        "globe": globe,
        "right_option": keyboard.Key.alt_r,
        "right_cmd": keyboard.Key.cmd_r,
        "right_ctrl": keyboard.Key.ctrl_r,
        "f5": keyboard.Key.f5,
    }
    hold_key = hold_keys[hold_key_name]
    typer = keyboard.Controller()
    loop = asyncio.get_running_loop()
    state = {"session": None, "stream": None, "latched": False, "last_tap": 0.0}

    typing_lock = asyncio.Lock()

    def retype(typed, target):
        # Keep the common prefix. Delete the rest of the old text, then type the new rest.
        keep = 0
        while keep < min(len(typed), len(target)) and typed[keep] == target[keep]:
            keep += 1
        for _ in range(len(typed) - keep):
            typer.tap(keyboard.Key.backspace)
        typer.type(target[keep:])

    async def show(session, target):
        """Make the text at the cursor equal to target. Calls run in order."""
        async with typing_lock:
            if target != session.typed:
                await loop.run_in_executor(None, retype, session.typed, target)
                session.typed = target

    async def finish(session):
        session.typed = ""

        def on_interim(text):
            if live and not session.cancelled:
                asyncio.create_task(show(session, text))

        try:
            text, delay_ms = await transcribe(session, key, mode, on_interim)
        except Exception as error:  # keep the listener alive after one bad session
            print(f"error: {error}")
            return
        if session.cancelled:
            await show(session, "")
            print("cancelled")
            return
        if not text:
            await show(session, "")
            print("no speech heard")
            return
        print(f"{delay_ms:.0f} ms after release: {text}")
        await show(session, text + " ")

    def start():
        if state["session"]:
            return
        session = Session()

        def on_audio(indata, frames, when, status):
            loop.call_soon_threadsafe(session.chunks.put_nowait, bytes(indata))

        stream = sd.RawInputStream(samplerate=RATE, channels=1, dtype="int16",
                                   blocksize=BLOCK, callback=on_audio)
        stream.start()
        state["session"], state["stream"] = session, stream
        asyncio.create_task(finish(session))
        if state["latched"]:
            loop.call_later(MAX_SESSION_S, lambda: state["session"] is session and stop())
            print("listening hands-free, press the key again to finish...")
        else:
            print("listening...")

    def stop(cancel=False):
        session, stream = state["session"], state["stream"]
        if not session:
            return
        latched, state["latched"] = state["latched"], False
        state["session"] = state["stream"] = None
        session.released_at = time.perf_counter()
        too_short = not latched and session.released_at - session.pressed_at < MIN_HOLD_S
        if too_short and not cancel:
            state["last_tap"] = session.released_at  # maybe the first press of a double press
        session.cancelled = cancel or too_short
        stream.stop()
        stream.close()
        # Queued after the audio callbacks that are already scheduled on the loop.
        loop.call_soon(session.chunks.put_nowait, END)

    def key_down():
        if state["session"]:
            if state["latched"]:
                stop()
            return
        state["latched"] = time.perf_counter() - state["last_tap"] < DOUBLE_PRESS_S
        start()

    def key_up():
        if not state["latched"]:
            stop()

    def other_key():
        # Another key while holding: this is a shortcut, not dictation.
        if state["session"] and not state["latched"]:
            stop(True)

    def on_press(pressed, injected=False):
        if injected:
            return  # our own typing
        loop.call_soon_threadsafe(key_down if pressed == hold_key else other_key)

    def on_release(released, injected=False):
        if not injected and released == hold_key:
            loop.call_soon_threadsafe(key_up)

    listener = Listener(on_press=on_press, on_release=on_release)
    listener.start()
    print(f"Hold {hold_key_name} to dictate ({mode}). Ctrl+C quits.")
    await asyncio.Event().wait()


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--key", default="globe",
                        choices=["globe", "right_option", "right_cmd", "right_ctrl", "f5"])
    parser.add_argument("--mode", default="SMART", choices=["SMART", "VERBATIM"])
    parser.add_argument("--no-live", action="store_true",
                        help="type only the final text, on release")
    parser.add_argument("--file", help="stream this 16 kHz s16le mono PCM file instead of the mic")
    args = parser.parse_args()
    key = load_key()
    try:
        if args.file:
            asyncio.run(run_file(args.file, key, args.mode))
        else:
            asyncio.run(run_hotkey(args.key, key, args.mode, not args.no_live))
    except KeyboardInterrupt:
        sys.exit(0)


if __name__ == "__main__":
    main()
