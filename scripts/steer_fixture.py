"""Steer or interrupt a fictional answer in an isolated Codex app-server session."""

from contextlib import ExitStack
from http.server import ThreadingHTTPServer
import json
import os
from pathlib import Path
import shutil
import subprocess
import threading
from uuid import UUID

from codex_fixture import CLI, _DIRECTORIES, _MARKER, _fixture, _private

_CLIENT = "memory_steer_fixture"


def _conversation(root, port, started, release, prompt, followup, interrupt):
    env = dict(HOME=root / "home", CODEX_HOME=root / "codex", TMPDIR=root / "tmp",
               PATH="/usr/bin:/bin")
    provider = ('model_providers.fixture={name="Fictional",'
                f'base_url="http://127.0.0.1:{port}/v1",'
                'wire_api="responses",requires_openai_auth=false,supports_websockets=false,'
                'request_max_retries=0,stream_max_retries=0,stream_idle_timeout_ms=7000}')
    command = [CLI, "app-server", "--stdio"]
    for feature in ("memories", "multi_agent", "hooks", "apps", "plugins", "shell_tool"):
        command.extend(["--disable", feature])
    for option in ("analytics.enabled=false", "feedback.enabled=false",
                   "check_for_update_on_startup=false", 'cli_auth_credentials_store="file"',
                   'sandbox_mode="read-only"', 'web_search="disabled"', "project_doc_max_bytes=0",
                   'model_provider="fixture"', 'model="fixture"', provider):
        command.extend(["-c", option])

    with subprocess.Popen(command, env=env, cwd=root / "work", stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, stderr=subprocess.DEVNULL) as child:
        def send(**request):
            child.stdin.write(json.dumps(request).encode() + b"\n")
            child.stdin.flush()

        completed = []

        def receive(index=None):
            if index is None and completed:
                return completed.pop(0)
            for line in child.stdout:
                message = json.loads(line)
                if message.get("method") == "turn/completed":
                    if index is None:
                        return message["params"]["turn"]
                    # Completion can precede the acknowledgement of turn/interrupt.
                    completed.append(message["params"]["turn"])
                elif message.get("id") == index and "method" not in message:
                    if "error" in message:
                        raise RuntimeError("Codex fixture request failed.")
                    return message["result"]
            raise RuntimeError("Codex fixture closed before the turn completed.")

        def request(index, method, **params):
            send(id=index, method=method, params=params)
            return receive(index)

        timer = threading.Timer(15, child.kill)
        timer.start()
        try:
            request(1, "initialize", clientInfo=dict(name=_CLIENT, version="1"))
            send(method="initialized", params={})
            result = request(2, "thread/start", modelProvider="fixture", model="fixture",
                             cwd=str(root / "work"), threadSource="user", sandbox="read-only")
            session = str(UUID(result["thread"]["id"]))
            turn = request(3, "turn/start", threadId=session,
                           input=[dict(type="text", text=prompt)])["turn"]["id"]
            if not started.wait(5):
                raise TimeoutError("The first request did not reach the local fixture.")
            message = [dict(type="text", text=followup)]
            if interrupt:
                request(4, "turn/interrupt", threadId=session, turnId=turn)
                stopped = receive()
                if stopped["id"] != turn or stopped["status"] != "interrupted":
                    raise RuntimeError("Codex did not interrupt the first turn.")
                turn = request(5, "turn/start", threadId=session, input=message)["turn"]["id"]
            else:
                steer = request(4, "turn/steer", threadId=session, expectedTurnId=turn,
                                input=message)
                if steer["turnId"] != turn:
                    raise RuntimeError("Codex steered a different turn.")
            release.set()
            done = receive()
            if done["id"] != turn or done["status"] != "completed":
                raise RuntimeError("Codex did not complete the follow-up.")
            return session
        finally:
            release.set()
            child.stdin.close()
            try:
                child.wait(timeout=3)
            except subprocess.TimeoutExpired:
                child.kill()
                raise
            finally:
                timer.cancel()
                timer.join()


def generate_steered(root: Path, prompt: str, followup: str, reply: str, *, interrupt=False) -> Path:
    """Send the follow-up during the first turn or just after interrupting it."""
    _private(root)
    if any(root.iterdir()) or not all(t.strip() for t in (prompt, followup, reply)):
        raise ValueError("Use an empty private directory and nonempty fictional dialogue.")
    root = root.resolve()
    started, release = threading.Event(), threading.Event()

    class Delayed(_fixture(reply)):
        def do_POST(self):
            # Keep the first answer in flight until Codex handles the follow-up.
            if self.path == "/v1/responses":
                started.set()
                if not release.wait(6):
                    self.send_error(504)
                    return
            try:
                super().do_POST()
            except (BrokenPipeError, ConnectionResetError):
                pass  # Codex may cancel the in-flight response when the steer arrives.

    with ExitStack() as rollback:
        for name in _DIRECTORIES:
            path = root / name
            path.mkdir(mode=0o700)
            rollback.callback(shutil.rmtree, path)
        with ThreadingHTTPServer(("127.0.0.1", 0), Delayed) as server:
            thread = threading.Thread(target=server.serve_forever, args=(0.05,), daemon=True)
            thread.start()
            try:
                session = _conversation(root, server.server_port, started, release, prompt, followup,
                                        interrupt)
            finally:
                server.shutdown()
                thread.join()
        path, = (root / "codex/sessions").glob(f"*/*/*/rollout-*-{session}.jsonl")
        if path.is_symlink() or not path.is_file() or path.lstat().st_nlink != 1:
            raise RuntimeError("Expected one private rollout.")
        with path.open("rb") as stream:
            meta = json.loads(stream.readline(64 * 1024))["payload"]
        if (meta.get("id") != session or meta.get("session_id") != session
                or meta.get("source") != "vscode" or meta.get("originator") != _CLIENT
                or meta.get("model_provider") != "fixture" or meta.get("cwd") != str(root / "work")):
            raise RuntimeError("Unexpected app-server source.")
        marker = root / _MARKER
        with os.fdopen(os.open(marker, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), "w") as f:
            rollback.callback(marker.unlink)
            f.write(session)
        rollback.pop_all()
        return path
