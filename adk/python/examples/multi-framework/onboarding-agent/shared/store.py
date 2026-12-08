import fcntl
import hashlib
import json
import threading
import uuid
from datetime import datetime, timezone
from pathlib import Path

DATA_DIR = Path(__file__).resolve().parent.parent / "data"
_lock = threading.Lock()


def load(name: str, default):
    path = DATA_DIR / name
    if not path.exists():
        return default
    return json.loads(path.read_text() or "null") or default


def save(name: str, data) -> None:
    with _lock:
        path = DATA_DIR / name
        tmp = path.with_suffix(".tmp")
        tmp.write_text(json.dumps(data, indent=2))
        tmp.replace(path)


GENESIS = "0" * 64
_EVENTS = DATA_DIR / "events.jsonl"
_LOCK_FILE = DATA_DIR / ".events.lock"


def _hash(prev_hash: str, event: dict) -> str:
    body = json.dumps(event, sort_keys=True, separators=(",", ":"))
    return hashlib.sha256((prev_hash + body).encode()).hexdigest()


def log_event(agent: str, action: str, parent: str | None = None,
              decision: str = "allow", **details) -> str:
    """Append one event to the hash chain and return its ID. Replaced by
    WeilStream in Phase 4.

    parent links the event to the request that caused it; decision records
    Writ's verdict ("allow" or "deny"). Each event carries the hash of the
    previous one, so editing any event breaks every hash after it.
    """
    event = {
        "event_id": f"evt-{uuid.uuid4().hex[:8]}",
        "time": datetime.now(timezone.utc).isoformat(timespec="seconds"),
        "agent": agent,
        "action": action,
        "parent": parent,
        "decision": decision,
        **details,
    }
    # flock so the HR and IT servers (separate processes) can both append.
    with _lock, _LOCK_FILE.open("w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        prev = read_events()
        prev_hash = prev[-1]["hash"] if prev else GENESIS
        event["prev_hash"] = prev_hash
        event["hash"] = _hash(prev_hash, event)
        with _EVENTS.open("a") as f:
            f.write(json.dumps(event) + "\n")
    return event["event_id"]


def read_events() -> list[dict]:
    if not _EVENTS.exists():
        return []
    return [json.loads(line) for line in _EVENTS.read_text().splitlines() if line.strip()]

