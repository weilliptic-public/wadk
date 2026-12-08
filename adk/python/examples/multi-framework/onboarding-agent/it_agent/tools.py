"""IT Agent tools, passed straight to the Weil LangChain agent.

@secured_user is Weil's on-chain permission check against the it-agent's own
wallet. Each system has its own grant/revoke tool, secured by the service that
owns it: email/slack/github by it.acme, prod-database by eng.acme. Whether the it-agent may touch a system is decided on-chain, so prod
access exists only while the engineering group has permitted it.
"""

from langchain_core.tools import tool

from shared.config import ENG_SERVICE, IT_SERVICE
from shared.store import load, save, log_event
from weil_ai.mcp import secured_user

AGENT = "it-agent"


def _account_id(name: str) -> str:
    return "acct-" + name.strip().lower().replace(" ", "-")


@tool
@secured_user(IT_SERVICE)
def create_account(name: str) -> dict:
    """Create a company account for a new hire. Returns the account ID."""
    acct = _account_id(name)
    accounts = load("accounts.json", {})
    if acct in accounts:
        return {"status": "exists", "account_id": acct}
    accounts[acct] = {"name": name, "systems": []}
    save("accounts.json", accounts)
    event_id = log_event(AGENT, "create_account", user=acct)
    return {"status": "created", "account_id": acct, "event_id": event_id}


def _grant(user: str, system: str) -> dict:
    accounts = load("accounts.json", {})
    acct = user if user in accounts else _account_id(user)
    if acct not in accounts:
        return {"status": "error", "reason": f"no account for {user}; create it first"}
    if system in accounts[acct]["systems"]:
        return {"status": "already_granted", "user": acct, "system": system}
    accounts[acct]["systems"].append(system)
    save("accounts.json", accounts)
    event_id = log_event(AGENT, "grant_access", user=acct, system=system)
    return {"status": "granted", "user": acct, "system": system, "event_id": event_id}


def _revoke(user: str, system: str) -> dict:
    accounts = load("accounts.json", {})
    acct = user if user in accounts else _account_id(user)
    if acct not in accounts or system not in accounts[acct]["systems"]:
        return {"status": "not_granted", "user": acct, "system": system}
    accounts[acct]["systems"].remove(system)
    save("accounts.json", accounts)
    event_id = log_event(AGENT, "revoke_access", user=acct, system=system)
    return {"status": "revoked", "user": acct, "system": system, "event_id": event_id}


# One grant/revoke tool per system, each secured by the service that owns it.
# email/slack/github are owned by it.acme; prod-database by the engineering
# group (eng.acme), so the it-agent wallet needs a purpose from them for prod.
@tool
@secured_user(IT_SERVICE)
def grant_email_access(user: str) -> dict:
    """Grant a user (name or account ID) access to email."""
    return _grant(user, "email")


@tool
@secured_user(IT_SERVICE)
def grant_slack_access(user: str) -> dict:
    """Grant a user (name or account ID) access to slack."""
    return _grant(user, "slack")


@tool
@secured_user(IT_SERVICE)
def grant_github_access(user: str) -> dict:
    """Grant a user (name or account ID) access to github."""
    return _grant(user, "github")


@tool
@secured_user(IT_SERVICE)
def revoke_email_access(user: str) -> dict:
    """Remove a user's access to email."""
    return _revoke(user, "email")


@tool
@secured_user(IT_SERVICE)
def revoke_slack_access(user: str) -> dict:
    """Remove a user's access to slack."""
    return _revoke(user, "slack")


@tool
@secured_user(IT_SERVICE)
def revoke_github_access(user: str) -> dict:
    """Remove a user's access to github."""
    return _revoke(user, "github")


@tool
@secured_user(ENG_SERVICE)
def grant_prod_database_access(user: str) -> dict:
    """Grant a user (name or account ID) access to prod-database."""
    return _grant(user, "prod-database")


@tool
@secured_user(ENG_SERVICE)
def revoke_prod_database_access(user: str) -> dict:
    """Remove a user's access to prod-database."""
    return _revoke(user, "prod-database")


TOOLS = [
    create_account,
    grant_email_access, grant_slack_access, grant_github_access,
    grant_prod_database_access,
    revoke_email_access, revoke_slack_access, revoke_github_access,
    revoke_prod_database_access,
]
