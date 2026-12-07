"""HR Agent tools (Google ADK). Plain functions with docstrings, which ADK
accepts directly as tools. ask_it_agent lives in hr_agent/agent.py because it
needs the IT agent's URL and this agent's identity."""
from shared.store import load, log_event, read_events
from weil_ai.mcp import secured_user

AGENT = "hr-agent"

@secured_user("hr.acme")
def get_new_hire(name: str) -> dict:
    """Look up a new hire's role, requested systems and notes by name."""
    for hire in load("hires.json", []):
        if hire["name"].lower() == name.strip().lower():
            log_event(AGENT, "get_new_hire", user=hire["name"])
            return {"status": "found", **hire}
    return {"status": "not_found", "name": name}

@secured_user("hr.acme")
def send_welcome_email(name: str, message: str) -> dict:
    """Send the new hire a welcome email (printed to the console for the demo)."""
    print(f"\n--- EMAIL to {name} ---\n{message}\n----------------------\n")
    event_id = log_event(AGENT, "send_welcome_email", user=name)
    return {"status": "sent", "to": name, "event_id": event_id}

@secured_user("hr.acme")
def query_access_history(user: str) -> dict:
    """List every access grant agents made for a user (agent, time, event ID),
    plus which systems are still active. Reads the event chain; this is the
    WeilStream query in Phase 4."""
    acct = user if user.startswith("acct-") else "acct-" + user.strip().lower().replace(" ", "-")
    events = [e for e in read_events() if e.get("user") == acct and e.get("decision") == "allow"]
    grants = [
        {k: e[k] for k in ("event_id", "agent", "time", "system")}
        for e in events if e["action"] == "grant_access"
    ]
    revoked = {e["system"] for e in events if e["action"] == "revoke_access"}
    active = [g["system"] for g in grants if g["system"] not in revoked]
    return {"user": acct, "grants": grants, "still_active": active}
