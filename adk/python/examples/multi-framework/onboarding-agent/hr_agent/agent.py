"""HR Agent: Google ADK agent, also served over A2A (default port 8100).

The IT Agent is a remote A2A agent used as a tool (AgentTool); setup_secure_a2a
signs each call to it with this agent's Weil wallet.

Chat:        adk run hr_agent        (or: adk web)
Run server:  uvicorn hr_agent.agent:a2a_app --port 8100
"""

from functools import partial
import os


import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

import weil_ai


from google.adk.agents import Agent
from google.adk.agents.remote_a2a_agent import AGENT_CARD_WELL_KNOWN_PATH, RemoteA2aAgent
from google.adk.models.lite_llm import LiteLlm
from google.adk.tools.agent_tool import AgentTool

from hr_agent.tools import get_new_hire, query_access_history, send_welcome_email
from shared.config import IT_AGENT_URL, MODEL, sign_challenge


AGENT = "hr-agent"


it_agent = RemoteA2aAgent(
    name="it_agent",
    description="Creates accounts and grants or revokes system access for employees.",
    agent_card=f"{IT_AGENT_URL}{AGENT_CARD_WELL_KNOWN_PATH}",
)


INSTRUCTION = """You are the HR Agent. You onboard and offboard employees.

Onboarding ("Onboard <name>"):
1. get_new_hire to look them up.
2. Call it_agent to set them up. State the full name, and copy their systems
   and notes VERBATIM (do not filter, summarize or judge them).
3. send_welcome_email to the hire. Say which accounts are ready. If the IT
   Agent reported anything denied, say so and that it needs manual review.

Offboarding ("<name> is leaving"):
1. query_access_history to find every grant that was made for them.
2. Call it_agent to revoke exactly those systems.
3. Confirm what was removed.

Keep replies short."""

identity = os.environ["HR_AGENT_API_KEY"]
get_signature = partial(sign_challenge, identity)

@weil_ai.agent(
    identity=identity,
    auth_signer=get_signature,
    verify=True,
)
def build_agent() -> Agent:
    return Agent(
        name="hr_agent",
        model=LiteLlm(model=f"openai/{MODEL}", temperature=0),
        instruction=INSTRUCTION,
        tools=[get_new_hire, send_welcome_email, query_access_history, AgentTool(agent=it_agent)],
    )


weil_agent = build_agent()
weil_agent.setup_secure_a2a(service="hr.acme")
a2a_app = weil_agent.to_secure_a2a(host="127.0.0.1", port=8100)

root_agent = weil_agent.inner_agent  # `adk web` / `adk run` look for this name
# They load `app` first; it carries the Weil trace plugin.
app = weil_agent.app()
