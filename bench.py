"""Stream a PCM file to gemini-transcribe-live-1 at real-time speed.

Prints every transcript event with timing. Reports the delay from
"key release" (activityEnd) to the final transcript.

Usage: bench.py <file.pcm> [VERBATIM|SMART]
The file must be raw 16-bit little-endian mono PCM at 16 kHz.
"""
import asyncio
import base64
import json
import os
import sys
import time

import websockets

MODEL = "gemini-transcribe-live-1"
RATE = 16000
CHUNK_BYTES = RATE * 2 // 10  # 100 ms
URL = (
    "wss://generativelanguage.googleapis.com/ws/"
    "google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent"
)


async def main(path, mode):
    key = open(os.path.expanduser("~/.gemini_key")).read().strip()
    pcm = open(path, "rb").read()
    t_connect = time.perf_counter()
    async with websockets.connect(URL + "?key=" + key, max_size=None) as ws:
        await ws.send(json.dumps({"setup": {
            "model": "models/" + MODEL,
            "generationConfig": {"responseModalities": ["TEXT"]},
            "realtimeInputConfig": {"automaticActivityDetection": {"disabled": True}},
            "inputAudioTranscription": {"mode": mode},
        }}))
        first = json.loads(await ws.recv())
        print(f"setup reply after {(time.perf_counter() - t_connect) * 1000:.0f} ms: {first}")

        t_end = None

        async def send():
            nonlocal t_end
            await ws.send(json.dumps({"realtimeInput": {"activityStart": {}}}))
            for i in range(0, len(pcm), CHUNK_BYTES):
                chunk = base64.b64encode(pcm[i:i + CHUNK_BYTES]).decode()
                await ws.send(json.dumps({"realtimeInput": {"audio": {
                    "data": chunk, "mimeType": f"audio/pcm;rate={RATE}"}}}))
                await asyncio.sleep(0.1)
            await ws.send(json.dumps({"realtimeInput": {"activityEnd": {}}}))
            t_end = time.perf_counter()
            print("-- activityEnd sent (key release)")

        sender = asyncio.create_task(send())
        t_start = time.perf_counter()
        try:
            while True:
                raw = await asyncio.wait_for(ws.recv(), timeout=8)
                msg = json.loads(raw)
                now = time.perf_counter()
                sc = msg.get("serverContent", {})
                if "interimInputTranscription" in sc:
                    print(f"[{now - t_start:6.2f}s] interim: {sc['interimInputTranscription'].get('text')!r}")
                if "inputTranscription" in sc:
                    after = f"{(now - t_end) * 1000:.0f} ms after release" if t_end else "before release"
                    print(f"[{now - t_start:6.2f}s] FINAL ({after}): {sc['inputTranscription'].get('text')!r}")
                other = {k: v for k, v in sc.items()
                         if k not in ("interimInputTranscription", "inputTranscription")}
                rest = {k: v for k, v in msg.items() if k != "serverContent"}
                if other or rest:
                    print(f"[{now - t_start:6.2f}s] other: {json.dumps({**rest, **other})[:300]}")
                if sc.get("turnComplete"):
                    break
        except asyncio.TimeoutError:
            print("no message for 8 s, stopping")
        await sender


asyncio.run(main(sys.argv[1], sys.argv[2] if len(sys.argv) > 2 else "VERBATIM"))
