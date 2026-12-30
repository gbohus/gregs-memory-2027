"""Produce a genuine Codex CLI rollout with a fictional reply on loopback.

The caller owns the private TemporaryDirectory and removes it after the trial.
Only the reply is simulated. Codex writes the session and its IDs itself.
"""

from contextlib import ExitStack
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import shutil
import subprocess
import threading
from uuid import UUID, uuid4

CLI = Path("/Applications/ChatGPT.app/Contents/Resources/codex-cli/CodexCLI.app/Contents/MacOS/codex")
_DIRECTORIES = ("codex", "home", "tmp", "work")
_MARKER = ".gm-cli-fixture"


def _fixture(reply):
    response_id = f"resp_{uuid4()}"
    message = dict(type="message", role="assistant", status="completed", phase="final_answer",
                   id=f"msg_{uuid4()}", content=[dict(type="output_text", text=reply, annotations=[])])
    events = [
        dict(type="response.created", response=dict(id=response_id, status="in_progress")),
        dict(type="response.output_item.done", output_index=0, item=message),
        dict(type="response.completed", response=dict(id=response_id, status="completed",
                                                      output=[message])),
    ]
    body = "".join(f"event: {e['type']}\ndata: {json.dumps(e)}\n\n" for e in events).encode()

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_POST(self):
            self.connection.settimeout(3)
            size = int(self.headers.get("Content-Length", "0"))
            if not 0 < size <= 1024 * 1024 or "Authorization" in self.headers:
                self.send_error(400)
                return
            self.rfile.read(size)
            if self.path != "/v1/responses":
                self.send_response(204)
                self.end_headers()
                return
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

    return Handler


def _turn(root, prompt, reply, session=None, *, workspace="work"):
    if (workspace not in ("work", "lantern", "personal", "atlas-west")
            or (session is not None and workspace != "work")):
        raise ValueError("Unexpected fixture workspace.")
    if not prompt.strip() or not reply.strip():
        raise ValueError("Expected a fictional prompt and reply.")
    # The CLI's --no-* selection flags apply only to a fresh prompt.
    fresh = (["--no-read-memories", "--no-subagents"] if session is None else
             ["--disable", "multi_agent", "--disable", "memories"])
    target = [] if session is None else ["resume", session]
    # No inherited credentials, plugins, proxy, user settings or ordinary threads.
    env = dict(HOME=root / "home", CODEX_HOME=root / "codex", TMPDIR=root / "tmp",
               PATH="/usr/bin:/bin")
    with ThreadingHTTPServer(("127.0.0.1", 0), _fixture(reply)) as server:
        provider = ('model_providers.fixture={name="Fictional",'
                    f'base_url="http://127.0.0.1:{server.server_port}/v1",'
                    'wire_api="responses",requires_openai_auth=false,supports_websockets=false,'
                    'request_max_retries=0,stream_max_retries=0,stream_idle_timeout_ms=4000}')
        command = [
            CLI, "exec", "--ignore-user-config", *fresh,
            "--skip-git-repo-check", "--sandbox", "read-only", "--web-search", "disabled",
            "--disable", "hooks", "--disable", "apps", "--disable", "plugins",
            "--disable", "shell_tool", "-c", "project_doc_max_bytes=0",
            "-c", "analytics.enabled=false", "-c", "feedback.enabled=false",
            "-c", "check_for_update_on_startup=false", "-c", 'cli_auth_credentials_store="file"',
            "-c", 'model_provider="fixture"', "-c", provider, "-m", "fixture", *target, "-",
        ]
        thread = threading.Thread(target=server.serve_forever, args=(0.05,), daemon=True)
        thread.start()
        try:
            subprocess.run(command, input=prompt.encode(), cwd=root / workspace, env=env,
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                           timeout=15, check=True)
        finally:
            server.shutdown()
            thread.join()


def _private(path):
    info = path.lstat()
    if path.is_symlink() or not path.is_dir() or info.st_uid != os.getuid() or info.st_mode & 0o077:
        raise ValueError("Expected a private fixture directory.")


def _rollout(root, *, workspace="work", previous=()):
    files = set((root / "codex/sessions").glob("*/*/*/rollout-*.jsonl"))
    if (len(files) != len(previous) + 1 or not files.issuperset(previous)
            or any(not f.is_file() or f.is_symlink() or f.lstat().st_nlink != 1 for f in files)):
        raise RuntimeError("Expected exactly one new Codex fixture rollout.")
    path, = files.difference(previous)
    with path.open("rb") as stream:
        meta = json.loads(stream.readline(64 * 1024))["payload"]
    session = str(UUID(meta["id"]))
    if (meta.get("model_provider") != "fixture" or meta.get("source") != "exec"
            or meta.get("cwd") != str(root / workspace) or meta.get("session_id") != session
            or not path.name.endswith(f"-{session}.jsonl")):
        raise ValueError("Unexpected Codex fixture origin.")
    return path, session


def generate(root: Path, prompt: str, reply: str) -> Path:
    """Run one fictional turn in a new, private, empty directory."""
    _private(root)
    if any(root.iterdir()):
        raise ValueError("Provide an empty private temporary directory.")
    root = root.resolve()
    with ExitStack() as rollback:
        for name in _DIRECTORIES:
            path = root / name
            path.mkdir(mode=0o700)
            rollback.callback(shutil.rmtree, path)
        _turn(root, prompt, reply)
        path, session = _rollout(root)
        marker = root / _MARKER
        fd = os.open(marker, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        rollback.callback(marker.unlink)
        with os.fdopen(fd, "w") as stream:
            stream.write(session)
        rollback.pop_all()
        return path


def generate_origins(root: Path, prompts, reply: str) -> list[Path]:
    """Start four independent threads within one disposable Codex profile."""
    atlas, lantern, personal, atlas_west = prompts
    paths = [generate(root, atlas, reply)]
    root = root.resolve()
    for workspace, prompt in (("lantern", lantern), ("personal", personal), ("atlas-west", atlas_west)):
        (root / workspace).mkdir(mode=0o700)
        _turn(root, prompt, reply, workspace=workspace)
        path, _ = _rollout(root, workspace=workspace, previous=paths)
        paths.append(path)
    return paths


def resume(root: Path, session: str, prompt: str, reply: str) -> Path:
    """Append one native turn to the exact private fixture created by generate."""
    _private(root)
    root = root.resolve()
    marker = root / _MARKER
    if {p.name for p in root.iterdir()} != {*_DIRECTORIES, _MARKER}:
        raise ValueError("Expected only the original fixture layout.")
    info = marker.lstat()
    if (marker.is_symlink() or not marker.is_file() or info.st_nlink != 1
            or info.st_uid != os.getuid() or info.st_mode & 0o077 or info.st_size != 36
            or marker.read_text() != session or str(UUID(session)) != session):
        raise ValueError("Expected the original private fixture ID.")
    for name in _DIRECTORIES:
        _private(root / name)
    if (any(p.is_symlink() for p in root.rglob("*"))
            or any((root / "codex" / f).exists() for f in ("auth.json", "config.toml", "hooks.json"))
            or any((root / "work").iterdir())):
        raise ValueError("Unexpected profile contents.")
    path, original = _rollout(root)
    if session != original:
        raise ValueError("Session does not match the fixture.")
    before = path.read_bytes()
    _turn(root, prompt, reply, session)
    if (_rollout(root) != (path, original) or path.stat().st_size <= len(before)
            or not path.read_bytes().startswith(before)):
        raise RuntimeError("Codex changed the original transcript.")
    return path
